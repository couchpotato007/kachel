//! The Wayland surface backend (SPEC 10.5, 10.6, ADR 0032): each bar is a layer-shell surface on its output. The GPU draws
//! each bar onto a `wgpu` surface on the same display (ADR 0063). Frames are paced by the frame callback; the connection
//! is a source of the event loop, so an idle shell does not wake up. The client is wayland-client with sctk; the GPU path
//! shares the connection's `wl_display`, so libwayland is needed (the devshell provides it, as Mesa's Wayland WSI does).

mod app;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::rc::Rc;

use app::{positioner_params, App, Bar, GpuSurface, Role};
use calloop::generic::Generic;
use calloop::{Interest, Mode, PostAction};
use kachel_ir::{Anchor, Runtime};
use kachel_render::{with_gpu, DrawList, FontSystem, Gpu, RenderError};
use kachel_ui::{BackendEvent, Keyboard, PopupDesc, Position, SurfaceBackend, SurfaceDesc, SurfaceId};
use niri_ipc::Output;
use smithay_client_toolkit::compositor::{CompositorState, FrameCallbackData};
use smithay_client_toolkit::globals::GlobalData;
use smithay_client_toolkit::output::OutputState;
use smithay_client_toolkit::reexports::protocols::xdg::shell::client::xdg_wm_base::XdgWmBase;
use smithay_client_toolkit::registry::RegistryState;
use smithay_client_toolkit::registry::SimpleGlobal;
use smithay_client_toolkit::seat::keyboard::Modifiers;
use smithay_client_toolkit::seat::SeatState;
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor as EdgeAnchor, KeyboardInteractivity, Layer, LayerShell, LayerSurface,
};
use smithay_client_toolkit::shell::xdg::popup::Popup;
use smithay_client_toolkit::shell::xdg::XdgPositioner;
use smithay_client_toolkit::shell::WaylandSurface;
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::wl_surface;
use wayland_client::{Connection, EventQueue, Proxy};
use wgpu::CurrentSurfaceTexture;

/// The namespace of the layer surfaces: a compositor may use it for its rules.
const NAMESPACE: &str = "kachel";

/// The layer-shell parameters of a surface (ADR 0032, ADR 0073): its anchor, the margins of its anchored edges (top, right,
/// bottom, left), its size, the space it reserves and its keyboard mode.
struct Layout {
    anchor: EdgeAnchor,
    margin: (i32, i32, i32, i32),
    size: (u32, u32),
    exclusive_zone: i32,
    keyboard: KeyboardInteractivity,
}

/// The layout of a surface from its desc: a bar is the full width of its output, at the height of the bar, with its space
/// reserved; a panel is anchored by its position, with its margin on the anchored edges, its size, and the zone and the
/// keyboard mode of its props (ADR 0073). The keyboard requests are set here; `wl_keyboard` is #116.
fn layout_of(desc: &SurfaceDesc) -> Layout {
    match &desc.panel {
        None => {
            let edge = match desc.anchor {
                Anchor::Top => EdgeAnchor::TOP,
                Anchor::Bottom => EdgeAnchor::BOTTOM,
            };
            Layout {
                anchor: edge | EdgeAnchor::LEFT | EdgeAnchor::RIGHT,
                margin: (0, 0, 0, 0),
                size: (0, desc.height.round().max(0.0) as u32),
                exclusive_zone: desc.height.round() as i32,
                keyboard: KeyboardInteractivity::None,
            }
        }
        Some(panel) => {
            let anchor = panel_anchor(panel.position);
            let gap = panel.margin.round() as i32;
            let on = |edge: EdgeAnchor| if anchor.contains(edge) { gap } else { 0 };
            Layout {
                anchor,
                margin: (on(EdgeAnchor::TOP), on(EdgeAnchor::RIGHT), on(EdgeAnchor::BOTTOM), on(EdgeAnchor::LEFT)),
                size: (desc.width.round().max(0.0) as u32, desc.height.round().max(0.0) as u32),
                exclusive_zone: panel.exclusive_zone.round() as i32,
                keyboard: match panel.keyboard {
                    Keyboard::Never => KeyboardInteractivity::None,
                    Keyboard::OnDemand => KeyboardInteractivity::OnDemand,
                    Keyboard::Exclusive => KeyboardInteractivity::Exclusive,
                },
            }
        }
    }
}

/// The anchor of a panel at `position`: its edges, none for the middle (the surface is centred then).
fn panel_anchor(position: Position) -> EdgeAnchor {
    match position {
        Position::TopLeft => EdgeAnchor::TOP | EdgeAnchor::LEFT,
        Position::TopCenter => EdgeAnchor::TOP,
        Position::TopRight => EdgeAnchor::TOP | EdgeAnchor::RIGHT,
        Position::MiddleLeft => EdgeAnchor::LEFT,
        Position::Middle => EdgeAnchor::empty(),
        Position::MiddleRight => EdgeAnchor::RIGHT,
        Position::BottomLeft => EdgeAnchor::BOTTOM | EdgeAnchor::LEFT,
        Position::BottomCenter => EdgeAnchor::BOTTOM,
        Position::BottomRight => EdgeAnchor::BOTTOM | EdgeAnchor::RIGHT,
    }
}

/// Sets the layer-shell requests of `layout` on `layer`; the caller commits.
fn apply(layer: &LayerSurface, layout: &Layout) {
    let (top, right, bottom, left) = layout.margin;
    layer.set_anchor(layout.anchor);
    layer.set_margin(top, right, bottom, left);
    layer.set_size(layout.size.0, layout.size.1);
    layer.set_exclusive_zone(layout.exclusive_zone);
    layer.set_keyboard_interactivity(layout.keyboard);
}

/// The connection, its event queue and the state of the client. The event loop and the backend share it.
struct Client {
    conn: Connection,
    queue: EventQueue<App>,
    app: App,
    next: u64,
}

impl Client {
    /// Reads what the server sent, dispatches it to the handlers, and flushes the requests the handlers made. Called when
    /// the connection is readable.
    fn pump(&mut self) {
        if let Some(guard) = self.queue.prepare_read() {
            match guard.read() {
                Ok(_) => {}
                Err(wayland_client::backend::WaylandError::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => fatal(&format!("the Wayland display failed: {e}")),
            }
        }
        if let Err(e) = self.queue.dispatch_pending(&mut self.app) {
            fatal(&format!("the Wayland display failed: {e}"));
        }
        if let Err(e) = self.conn.flush() {
            fatal(&format!("the Wayland display failed: {e}"));
        }
    }

    fn bar(&mut self, id: SurfaceId) -> Option<&mut Bar> {
        self.app.bars.iter_mut().find(|bar| bar.id == id)
    }
}

/// A lost display ends the run: no bar can be shown on it any more (E0016).
fn fatal(message: &str) -> ! {
    eprintln!("error[E0016]: {message}");
    std::process::exit(1);
}

/// The file descriptor of the connection, for the event loop.
struct ConnFd(Connection);

impl AsFd for ConnFd {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

/// The Wayland backend of a run: the bars are layer-shell surfaces on the outputs of the display (ADR 0032).
pub struct WaylandBackend {
    client: Rc<RefCell<Client>>,
}

/// Why the backend could not connect: the display cannot be reached or used (E0016, the text is the message), or the
/// run-time library of the client cannot be loaded (E0030, the text is the message).
#[derive(Debug)]
pub enum BackendError {
    Display(String),
    Library(String),
}

impl WaylandBackend {
    /// Connects to the display named by `$WAYLAND_DISPLAY` and binds the globals the backend needs: the compositor, the
    /// layer shell, the seats and the outputs. The outputs are known when this returns.
    pub fn connect() -> Result<WaylandBackend, BackendError> {
        let conn = Connection::connect_to_env().map_err(|e| match e {
            // wayland-client loads libwayland-client.so when it connects (wayland-sys, feature `dlopen`).
            wayland_client::ConnectError::NoWaylandLib => BackendError::Library(
                "libwayland-client.so cannot be loaded, so the bars cannot open on the display: run inside `nix develop` \
                 or use the `kachel` package (`nix build .#kachel`)"
                    .to_string(),
            ),
            e => BackendError::Display(format!("there is no Wayland display: {e}")),
        })?;
        let (globals, mut queue) = registry_queue_init::<App>(&conn)
            .map_err(|e| BackendError::Display(format!("the Wayland display failed: {e}")))?;
        let qh = queue.handle();
        let missing = |what: &str| BackendError::Display(format!("the Wayland display has no {what}"));
        let compositor = CompositorState::bind(&globals, &qh).map_err(|_| missing("wl_compositor"))?;
        let layer_shell = LayerShell::bind(&globals, &qh).map_err(|_| missing("layer shell (zwlr_layer_shell_v1)"))?;
        let mut app = App {
            registry_state: RegistryState::new(&globals),
            output_state: OutputState::new(&globals, &qh),
            seat_state: SeatState::new(&globals, &qh),
            compositor,
            layer_shell,
            xdg_wm_base: globals.bind::<XdgWmBase, _, _>(&qh, 1..=6, GlobalData).ok(),
            seat: None,
            input_serial: None,
            pointer: None,
            keyboard: None,
            focus: None,
            modifiers: Modifiers::default(),
            bars: Vec::new(),
            events: Vec::new(),
        };
        // The first roundtrip gets the outputs and seats; the second gets the names and sizes that xdg-output sends after them.
        for _ in 0..2 {
            queue.roundtrip(&mut app).map_err(|e| BackendError::Display(format!("the Wayland display failed: {e}")))?;
        }
        app.events.clear();
        Ok(WaylandBackend { client: Rc::new(RefCell::new(Client { conn, queue, app, next: 0 })) })
    }

    /// The outputs of the display, by name, as they are now.
    pub fn outputs(&self) -> BTreeMap<String, Output> {
        self.client.borrow().app.output_records(None)
    }
}

/// The buffer scale of a surface for the scale of its output: the next whole number, at least 1. A fractional output is
/// rendered at that scale, and the compositor scales the buffer down (ADR 0032).
pub fn buffer_scale(scale: f32) -> i32 {
    scale.ceil().max(1.0) as i32
}

impl SurfaceBackend for WaylandBackend {
    fn render_scale(&self, scale: f32) -> f32 {
        buffer_scale(scale) as f32
    }

    fn start(&mut self, runtime: &mut Runtime<'_>) {
        let handle = runtime.loop_handle();
        let client = Rc::clone(&self.client);
        let conn = client.borrow().conn.clone();
        handle
            .insert_source(Generic::new(ConnFd(conn), Interest::READ, Mode::Level), move |_, _, _| {
                client.borrow_mut().pump();
                Ok::<_, io::Error>(PostAction::Continue)
            })
            .expect("the event loop accepts the Wayland connection");
        // The outputs are known before `main` runs, so that `shell.bar` finds them (W0007 otherwise).
        runtime.set_outputs(self.outputs());
        runtime.keep_alive();
    }

    fn open(&mut self, desc: &SurfaceDesc) -> Result<SurfaceId, String> {
        // Popups are `xdg_popup` surfaces of their parent (#119); bars and panels are layer surfaces (ADR 0073).
        if let Some(popup) = &desc.popup {
            return self.open_popup(desc, popup);
        }
        let mut client = self.client.borrow_mut();
        let Some(output) = client.app.output_named(&desc.output) else {
            return Err(format!("there is no output `{}` on the Wayland display", desc.output));
        };
        let qh = client.queue.handle();
        let surface = client.app.compositor.create_surface(&qh);
        surface.set_buffer_scale(buffer_scale(desc.scale));
        let layer =
            client.app.layer_shell.create_layer_surface(&qh, surface, Layer::Top, Some(NAMESPACE), Some(&output));
        apply(&layer, &layout_of(desc));
        // The first commit has no buffer: the compositor answers with the configure that allows the first frame.
        layer.commit();
        client.next += 1;
        let id = SurfaceId(client.next);
        client.app.bars.push(Bar {
            gpu: None,
            id,
            role: Role::Layer(layer),
            size: (desc.width, desc.height),
            configured: false,
            frame_pending: false,
            closed: false,
        });
        let _ = client.conn.flush();
        Ok(id)
    }

    fn resize(&mut self, id: SurfaceId, desc: &SurfaceDesc) -> bool {
        if let Some(popup) = &desc.popup {
            return self.reposition(id, desc, popup);
        }
        // Only panels move in place: a bar belongs to its output and is reopened instead.
        if desc.panel.is_none() {
            return false;
        }
        let mut client = self.client.borrow_mut();
        let Some(bar) = client.app.bars.iter_mut().find(|bar| bar.id == id) else {
            return false;
        };
        let Role::Layer(layer) = &bar.role else {
            return false;
        };
        apply(layer, &layout_of(desc));
        layer.commit();
        bar.size = (desc.width, desc.height);
        // The compositor answers the change with a configure, which brings the size; the panel is drawn again then.
        bar.configured = false;
        let _ = client.conn.flush();
        true
    }

    fn close(&mut self, id: SurfaceId) {
        let mut client = self.client.borrow_mut();
        // The GPU surface goes before the layer surface it is drawn on (ADR 0063).
        for bar in client.app.bars.iter_mut().filter(|bar| bar.id == id) {
            bar.gpu = None;
        }
        client.app.bars.retain(|bar| bar.id != id);
        let _ = client.conn.flush();
    }

    fn ready(&self, id: SurfaceId) -> Option<(f32, f32)> {
        let mut client = self.client.borrow_mut();
        let bar = client.bar(id)?;
        (bar.configured && !bar.frame_pending && !bar.closed).then_some(bar.size)
    }

    fn present(&mut self, id: SurfaceId, list: &DrawList, fonts: &mut FontSystem) -> Result<bool, RenderError> {
        self.present_gpu(id, list, fonts)
    }

    fn take_events(&mut self) -> Vec<BackendEvent> {
        std::mem::take(&mut self.client.borrow_mut().app.events)
    }

    fn paces_frames(&self) -> bool {
        true
    }
}

impl WaylandBackend {
    /// Draws the list on the GPU onto the bar's surface (ADR 0063). The GPU and the surface are made on the first frame;
    /// the surface is configured for the pixel size of the list. The frame callback is requested before the present,
    /// which commits the surface. Ok(false) when the surface has no texture this time (the damage stays).
    fn present_gpu(&mut self, id: SurfaceId, list: &DrawList, fonts: &mut FontSystem) -> Result<bool, RenderError> {
        let mut client = self.client.borrow_mut();
        let qh = client.queue.handle();
        let conn = client.conn.clone();
        let display = client.conn.backend().display_ptr().cast::<c_void>();
        let Some(bar) = client.app.bars.iter_mut().find(|bar| bar.id == id) else {
            return Ok(true);
        };
        let wl: wl_surface::WlSurface = bar.wl_surface().clone();
        let window = wl.id().as_ptr().cast::<c_void>();
        let (width, height) = (list.width, list.height);
        let presented = with_gpu(
            || Gpu::for_wayland_display(display),
            |gpu| {
                if bar.gpu.is_none() {
                    // SAFETY: the display outlives the GPU, and the bar's `wl_surface` outlives its GPU surface: `close`
                    // drops the GPU surface before the layer surface.
                    let surface = unsafe { gpu.wayland_surface(display, window) }.map_err(RenderError::NoAdapter)?;
                    bar.gpu = Some(GpuSurface { surface, size: None, format: wgpu::TextureFormat::Rgba8Unorm });
                }
                let slot = bar.gpu.as_mut().expect("the GPU surface was made above");
                if slot.size != Some((width, height)) {
                    slot.format =
                        gpu.configure_surface(&slot.surface, width, height).map_err(RenderError::NoAdapter)?;
                    slot.size = Some((width, height));
                }
                let mut acquired = slot.surface.get_current_texture();
                if matches!(acquired, CurrentSurfaceTexture::Outdated | CurrentSurfaceTexture::Lost) {
                    // The surface changed under us: configure it once more and ask again.
                    slot.format =
                        gpu.configure_surface(&slot.surface, width, height).map_err(RenderError::NoAdapter)?;
                    acquired = slot.surface.get_current_texture();
                }
                let texture = match acquired {
                    CurrentSurfaceTexture::Success(texture) | CurrentSurfaceTexture::Suboptimal(texture) => texture,
                    CurrentSurfaceTexture::Timeout | CurrentSurfaceTexture::Occluded => return Ok(false),
                    other => return Err(RenderError::NoAdapter(format!("the surface gives no texture: {other:?}"))),
                };
                let view = texture.texture.create_view(&wgpu::TextureViewDescriptor::default());
                gpu.render_into(list, fonts, &view, slot.format)?;
                drop(view);
                wl.damage_buffer(0, 0, width as i32, height as i32);
                wl.frame(&qh, FrameCallbackData(wl.clone()));
                gpu.present(texture);
                Ok(true)
            },
        )?;
        if presented {
            bar.frame_pending = true;
        }
        let _ = conn.flush();
        Ok(presented)
    }
}

impl WaylandBackend {
    /// Opens a popup as an `xdg_popup` (#119): its parent is the layer surface it is anchored to, or the popup it is a popup
    /// of. The positioner comes from the desc (`positioner_params`). The popup takes its grab, with the serial of the last
    /// press or key, when it asks for one and every popup above it is grabbed (ADR 0072 point 8). The grab is requested
    /// before the first commit. Without an `xdg_wm_base` the popup is refused.
    fn open_popup(&mut self, desc: &SurfaceDesc, popup: &PopupDesc) -> Result<SurfaceId, String> {
        let mut guard = self.client.borrow_mut();
        let Client { conn, queue, app, next } = &mut *guard;
        let qh = queue.handle();
        let Some(xdg) = app.xdg_wm_base.as_ref() else {
            return Err("the compositor has no xdg_wm_base: popups cannot be shown".to_string());
        };
        let (wm5, wm6) = (
            SimpleGlobal::<XdgWmBase, 5>::from_bound(xdg.clone()),
            SimpleGlobal::<XdgWmBase, 6>::from_bound(xdg.clone()),
        );
        let Some(parent) = app.bars.iter().find(|bar| bar.id == popup.parent) else {
            return Err("the parent of the popup is not open".to_string());
        };
        let parent_grabbed = match &parent.role {
            Role::Layer(_) => true,
            Role::Popup { grabbed, .. } => *grabbed,
        };
        let surface = app.compositor.create_surface(&qh);
        surface.set_buffer_scale(buffer_scale(desc.scale));
        let positioner = XdgPositioner::new(&wm6).map_err(|e| format!("the positioner cannot be made: {e}"))?;
        configure_positioner(&positioner, popup, (desc.width, desc.height));
        let made = match &parent.role {
            Role::Layer(layer) => {
                let made = Popup::from_surface(None, &positioner, &qh, surface, &wm5)
                    .map_err(|e| format!("the popup cannot be made: {e}"))?;
                layer.get_popup(made.xdg_popup());
                made
            }
            Role::Popup { popup: outer, .. } => {
                Popup::from_surface(Some(outer.xdg_surface()), &positioner, &qh, surface, &wm5)
                    .map_err(|e| format!("the popup cannot be made: {e}"))?
            }
        };
        let mut grabbed = false;
        if popup.grab && parent_grabbed {
            if let (Some(seat), Some(serial)) = (app.seat.as_ref(), app.input_serial) {
                made.xdg_popup().grab(seat, serial);
                grabbed = true;
            }
        }
        made.wl_surface().commit();
        *next += 1;
        let id = SurfaceId(*next);
        app.bars.push(Bar {
            gpu: None,
            id,
            role: Role::Popup { popup: made, grabbed },
            size: (desc.width, desc.height),
            configured: false,
            frame_pending: false,
            closed: false,
        });
        let _ = conn.flush();
        Ok(id)
    }

    /// Moves the open popup `id` to the place of `desc` in place (#119): `xdg_popup.reposition` with a new positioner, on an
    /// `xdg_wm_base` of version 3 or later (else false: the shell reopens it). The popup is drawn again when the configure of
    /// the reposition comes.
    fn reposition(&mut self, id: SurfaceId, desc: &SurfaceDesc, popup: &PopupDesc) -> bool {
        let mut guard = self.client.borrow_mut();
        let Client { conn, app, next, .. } = &mut *guard;
        let Some(xdg) = app.xdg_wm_base.as_ref() else {
            return false;
        };
        if xdg.version() < 3 {
            return false;
        }
        let Some(bar) = app.bars.iter_mut().find(|bar| bar.id == id) else {
            return false;
        };
        let Role::Popup { popup: own, .. } = &bar.role else {
            return false;
        };
        let Ok(positioner) = XdgPositioner::new(&SimpleGlobal::<XdgWmBase, 6>::from_bound(xdg.clone())) else {
            return false;
        };
        configure_positioner(&positioner, popup, (desc.width, desc.height));
        *next += 1;
        own.reposition(&positioner, *next as u32);
        bar.size = (desc.width, desc.height);
        bar.configured = false;
        let _ = conn.flush();
        true
    }
}

/// Sets the requests of the positioner of `popup` for a popup of `size` (#119): its size, its anchor rectangle (rounded, at
/// least 1 px), and the anchor, gravity, offset and constraint adjustment of `positioner_params`.
fn configure_positioner(positioner: &XdgPositioner, popup: &PopupDesc, size: (f32, f32)) {
    let (anchor, gravity, (x, y), adjustment) = positioner_params(popup);
    let rect = popup.anchor;
    positioner.set_size((size.0.round() as i32).max(1), (size.1.round() as i32).max(1));
    positioner.set_anchor_rect(
        rect.x.round() as i32,
        rect.y.round() as i32,
        (rect.w.round() as i32).max(1),
        (rect.h.round() as i32).max(1),
    );
    positioner.set_anchor(anchor);
    positioner.set_gravity(gravity);
    positioner.set_offset(x, y);
    positioner.set_constraint_adjustment(adjustment);
}

#[cfg(test)]
mod tests {
    use super::buffer_scale;

    #[test]
    fn a_fractional_scale_is_rendered_at_the_next_whole_number() {
        assert_eq!(buffer_scale(1.0), 1);
        assert_eq!(buffer_scale(1.25), 2);
        assert_eq!(buffer_scale(1.5), 2);
        assert_eq!(buffer_scale(2.0), 2);
        assert_eq!(buffer_scale(0.5), 1);
    }
}
