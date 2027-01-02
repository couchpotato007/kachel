//! The Wayland surface backend (SPEC 10.5, 10.6, ADR 0032): each bar is a layer-shell surface on its output, each window an
//! `xdg_toplevel` (ADR 0099). The GPU draws
//! each bar onto a `wgpu` surface on the same display (ADR 0063). Frames are paced by the frame callback; the backend
//! lives on the render thread (ADR 0078), whose loop waits for the connection, so an idle shell does not wake up. The
//! client is wayland-client with sctk; the GPU path shares the connection's `wl_display`, so libwayland is needed (the devshell
//! provides it, as Mesa's Wayland WSI does).

mod app;
mod lock;
mod repeat;
mod transfer;

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::time::{Duration, Instant};

use app::{anchor_rect, positioner_params, App, Bar, EarlyKeys, GpuSurface, Keys, Role};
use kachel_ir::Anchor;
use kachel_lock::Granted;
use kachel_render::{with_gpu, DrawList, FontSystem, Gpu, RenderError};
use kachel_ui::{
    BackendEvent, Display, Keyboard, Paste, PopupDesc, Position, SurfaceBackend, SurfaceDesc, SurfaceId, Token,
    WindowDesc,
};
use lock::frame_fits;
pub use lock::LockError;
use niri_ipc::Output;
use repeat::Repeat;
use smithay_client_toolkit::activation::ActivationState;
use smithay_client_toolkit::compositor::{CompositorState, FrameCallbackData, Region};
use smithay_client_toolkit::data_device_manager::DataDeviceManagerState;
use smithay_client_toolkit::output::OutputState;
use smithay_client_toolkit::reexports::protocols::xdg::shell::client::xdg_wm_base::XdgWmBase;
use smithay_client_toolkit::registry::RegistryState;
use smithay_client_toolkit::registry::SimpleGlobal;
use smithay_client_toolkit::seat::keyboard::Modifiers;
use smithay_client_toolkit::seat::SeatState;
use smithay_client_toolkit::session_lock::SessionLockState;
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor as EdgeAnchor, KeyboardInteractivity, Layer, LayerShell, LayerSurface,
};
use smithay_client_toolkit::shell::xdg::popup::Popup;
use smithay_client_toolkit::shell::xdg::window::{Window, WindowDecorations};
use smithay_client_toolkit::shell::xdg::{XdgPositioner, XdgShell, XdgSurface};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shm::Shm;
use transfer::Transfers;
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::wl_surface;
use wayland_client::{Connection, EventQueue, Proxy};
use wgpu::CurrentSurfaceTexture;

/// The namespace of the layer surfaces: a compositor may use it for its rules.
const NAMESPACE: &str = "kachel";

/// The namespace of the backgrounds (ADR 0091), so that a rule can place them alone (niri: `place-within-backdrop`).
const BACKGROUND_NAMESPACE: &str = "kachel-background";

/// The layer-shell parameters of a surface (ADR 0032, ADR 0073): its anchor, the margins of its anchored edges (top, right,
/// bottom, left), its size, the space it reserves and its keyboard mode.
struct Layout {
    anchor: EdgeAnchor,
    margin: (i32, i32, i32, i32),
    size: (u32, u32),
    exclusive_zone: i32,
    keyboard: KeyboardInteractivity,
    /// Whether the surface takes no pointer input: an empty input region (ADR 0114).
    click_through: bool,
}

/// The layout of a surface from its desc: a bar is the full width of its output, at the height of the bar, with its space
/// reserved; a panel is anchored by its position, with its margin on the anchored edges, its size, and the zone and the
/// keyboard mode of its props (ADR 0073). The keyboard requests are set here; `wl_keyboard` is #116.
fn layout_of(desc: &SurfaceDesc) -> Layout {
    match &desc.panel {
        // The size 0 is the size between the edges; the zone -1 means that the bars do not push it aside.
        None if desc.anchor == Anchor::All => Layout {
            anchor: EdgeAnchor::all(),
            margin: (0, 0, 0, 0),
            size: (0, 0),
            exclusive_zone: -1,
            keyboard: KeyboardInteractivity::None,
            click_through: false,
        },
        None => {
            let edge = if desc.anchor == Anchor::Top { EdgeAnchor::TOP } else { EdgeAnchor::BOTTOM };
            Layout {
                anchor: edge | EdgeAnchor::LEFT | EdgeAnchor::RIGHT,
                margin: (0, 0, 0, 0),
                size: (0, desc.height.round().max(0.0) as u32),
                exclusive_zone: desc.height.round() as i32,
                keyboard: KeyboardInteractivity::None,
                click_through: false,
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
                // Layer-shell knows one negative zone, -1: the surface ignores the zones of the others (#429).
                exclusive_zone: if panel.exclusive_zone < 0.0 { -1 } else { panel.exclusive_zone.round() as i32 },
                keyboard: match panel.keyboard {
                    Keyboard::Never => KeyboardInteractivity::None,
                    Keyboard::OnDemand => KeyboardInteractivity::OnDemand,
                    Keyboard::Exclusive => KeyboardInteractivity::Exclusive,
                },
                click_through: panel.click_through,
            }
        }
    }
}

/// How the layer surface of `desc` comes to the keyboard focus. A background is no bar: nothing is lent to it.
fn keys_of(desc: &SurfaceDesc) -> Keys {
    match &desc.panel {
        Some(panel) if panel.keyboard == Keyboard::Exclusive => Keys::Exclusive,
        None if desc.anchor != Anchor::All => Keys::Lent,
        _ => Keys::Other,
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

/// Sets the layer-shell requests of `layout` on `layer`; the caller commits. A click-through surface gets an empty input
/// region, so that the pointer passes it (ADR 0114); any other gets the whole surface. If the region cannot be made, the
/// input region stays as it is.
fn apply(layer: &LayerSurface, compositor: &CompositorState, layout: &Layout) {
    let (top, right, bottom, left) = layout.margin;
    layer.set_anchor(layout.anchor);
    layer.set_margin(top, right, bottom, left);
    layer.set_size(layout.size.0, layout.size.1);
    layer.set_exclusive_zone(layout.exclusive_zone);
    layer.set_keyboard_interactivity(layout.keyboard);
    if layout.click_through {
        if let Ok(region) = Region::new(compositor) {
            layer.wl_surface().set_input_region(Some(region.wl_region()));
        }
    } else {
        layer.wl_surface().set_input_region(None);
    }
}

/// The longest that a popup that grabs waits for the keyboard focus of its parent: niri gives it within about 10 ms.
const FOCUS_WAIT: Duration = Duration::from_millis(100);

/// The state of the client, its event queue and the connection. The order is the order of the drop: the GPU surfaces of the
/// state go first, since the Vulkan driver still uses the connection for them, and the connection goes last. A backend that is
/// dropped with open surfaces, as after the unlock (#307), crashed in the driver otherwise.
struct Client {
    app: App,
    queue: EventQueue<App>,
    conn: Connection,
    next: u64,
}

impl Client {
    /// Reads what the server sent, if anything, dispatches it to the handlers, and flushes the requests the handlers made.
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
        // The transfers go on as far as the pipes allow; a read that ended is a `Pasted` event (ADR 0101, #255, point
        // 10).
        for (number, text) in self.app.transfers.step(std::time::Instant::now()) {
            self.app.events.push(BackendEvent::Pasted { number, text });
        }
        self.flush();
    }

    /// Brings the keyboard focus to `parent` before a popup that grabs opens on it (ADR 0072, #272). The compositor (niri)
    /// keeps the focus where it is while a grab lasts, so a grab that comes before the focus leaves the menu without keys.
    /// A bar has no keyboard: it gets it lent until its last such popup closes. A compositor that gives no focus costs
    /// `FOCUS_WAIT`, and the popup opens without keys.
    fn focus_for_grab(&mut self, parent: SurfaceId) {
        if self.app.focus == Some(parent) || self.app.keyboard.is_none() || self.app.input_serial.is_none() {
            return;
        }
        let Some(bar) = self.app.bars.iter().find(|bar| bar.id == parent) else {
            return;
        };
        match (&bar.role, bar.keys) {
            (Role::Layer(layer), Keys::Lent) => {
                layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
                layer.commit();
            }
            (_, Keys::Exclusive) => {}
            (_, _) => return,
        }
        self.flush();
        let end = Instant::now() + FOCUS_WAIT;
        while self.app.focus != Some(parent) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(1));
            self.pump();
        }
    }

    /// Takes the keyboard back from the bar `id` when no popup that grabs is open on it any more (`focus_for_grab`).
    fn end_loan(&mut self, id: SurfaceId) {
        if self.app.bars.iter().any(|bar| bar.grab_parent() == Some(id)) {
            return;
        }
        if let Some(Bar { role: Role::Layer(layer), keys: Keys::Lent, .. }) = self.app.bars.iter().find(|b| b.id == id)
        {
            layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            layer.commit();
        }
    }

    /// Sends the requests the handlers and the transfers made.
    fn flush(&self) {
        if let Err(e) = self.conn.flush() {
            fatal(&format!("the Wayland display failed: {e}"));
        }
    }
}

/// A lost display ends the run: no bar can be shown on it any more (E0016).
fn fatal(message: &str) -> ! {
    eprintln!("error[E0016]: {message}");
    std::process::exit(1);
}

/// The Wayland backend of a run: the bars are layer-shell surfaces on the outputs of the display (ADR 0032).
pub struct WaylandBackend {
    client: Client,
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
        WaylandBackend::connect_display(false).map_err(LockError::into_backend)
    }

    /// The connection of `connect` (`locking` false) and of `connect_lock` (`locking` true). A lock binds the session lock
    /// and `wl_shm` instead of needing the layer shell, which is then optional (ADR 0117). A display without the session
    /// lock protocol is `Unsupported`. The outputs are known when this returns.
    pub(crate) fn connect_display(locking: bool) -> Result<WaylandBackend, LockError> {
        let conn = Connection::connect_to_env().map_err(|e| {
            LockError::Backend(match e {
                // wayland-client loads libwayland-client.so when it connects (wayland-sys, feature `dlopen`).
                wayland_client::ConnectError::NoWaylandLib => BackendError::Library(
                    "libwayland-client.so cannot be loaded, so the bars cannot open on the display: run inside `nix develop` \
                     or use the `kachel` package (`nix build .#kachel`)"
                        .to_string(),
                ),
                e => BackendError::Display(format!("there is no Wayland display: {e}")),
            })
        })?;
        let (globals, mut queue) = registry_queue_init::<App>(&conn)
            .map_err(|e| LockError::Backend(BackendError::Display(format!("the Wayland display failed: {e}"))))?;
        let qh = queue.handle();
        let missing =
            |what: &str| LockError::Backend(BackendError::Display(format!("the Wayland display has no {what}")));
        if locking {
            let names: Vec<String> =
                globals.contents().clone_list().into_iter().map(|global| global.interface).collect();
            if !lock::has_global(&names, "ext_session_lock_manager_v1") {
                return Err(LockError::Unsupported);
            }
        }
        let compositor = CompositorState::bind(&globals, &qh).map_err(|_| missing("wl_compositor"))?;
        let layer_shell = if locking {
            LayerShell::bind(&globals, &qh).ok()
        } else {
            Some(LayerShell::bind(&globals, &qh).map_err(|_| missing("layer shell (zwlr_layer_shell_v1)"))?)
        };
        let transfers = Transfers::new(conn.as_fd());
        let mut app = App {
            registry_state: RegistryState::new(&globals),
            output_state: OutputState::new(&globals, &qh),
            seat_state: SeatState::new(&globals, &qh),
            compositor,
            layer_shell,
            session_lock_state: locking.then(|| SessionLockState::new(&globals, &qh)),
            shm: if locking { Shm::bind(&globals, &qh).ok() } else { None },
            lock: None,
            xdg_shell: XdgShell::bind(&globals, &qh).ok(),
            seat: None,
            input_serial: None,
            input_surface: None,
            pointer: None,
            keyboard: None,
            focus: None,
            entered: None,
            modifiers: Modifiers::default(),
            early: EarlyKeys::default(),
            repeat: Repeat::default(),
            bars: Vec::new(),
            events: Vec::new(),
            // No data device manager is no clipboard, not a failed start (ADR 0101, #255, point 12).
            data_device_manager: DataDeviceManagerState::bind(&globals, &qh).ok(),
            data_device: None,
            transfers,
            copy_source: None,
            clipboard: None,
            next_paste: 0,
            // No xdg-activation global is no activation token, not a failed start (ADR 0103, point 5 and its Details).
            activation: ActivationState::bind(&globals, &qh).ok(),
            next_token: 0,
        };
        // The first roundtrip gets the outputs and seats; the second gets the names and sizes that xdg-output sends after them.
        for _ in 0..2 {
            queue
                .roundtrip(&mut app)
                .map_err(|e| LockError::Backend(BackendError::Display(format!("the Wayland display failed: {e}"))))?;
        }
        app.events.clear();
        Ok(WaylandBackend { client: Client { conn, queue, app, next: 0 } })
    }
}

/// The buffer scale of a surface for the scale of its output: the next whole number, at least 1. A fractional output is
/// rendered at that scale, and the compositor scales the buffer down (ADR 0032).
pub fn buffer_scale(scale: f32) -> i32 {
    scale.ceil().max(1.0) as i32
}

impl Display for WaylandBackend {
    fn outputs(&self) -> BTreeMap<String, Output> {
        self.client.app.output_records(None)
    }

    /// The epoll of the display and the pipes of the clipboard, so that the loop wakes for both (ADR 0101, #255, point
    /// 12).
    fn connection(&self) -> OwnedFd {
        self.client.app.transfers.connection()
    }

    fn pump(&mut self) {
        self.client.pump();
    }

    fn wake(&self) -> Option<std::time::Instant> {
        // The earlier of the key repeat and the deadline of a transfer. A wake for a transfer does not repeat early:
        // `due` waits for the repeat's own time. Events that a present added (`lock_shown`) are due at once.
        if !self.client.app.events.is_empty() {
            return Some(std::time::Instant::now());
        }
        match (self.client.app.repeat.wake(), self.client.app.transfers.wake()) {
            (Some(repeat), Some(transfer)) => Some(repeat.min(transfer)),
            (repeat, transfer) => repeat.or(transfer),
        }
    }

    fn woke(&mut self) {
        self.client.app.due_repeat();
    }
}

impl SurfaceBackend for WaylandBackend {
    fn bar_ground(&self) -> [u8; 4] {
        [0, 0, 0, 0]
    }

    /// Unlocks the session and ends this connection's lock. Only a `Granted` from `kachel_lock` gets here, and the roundtrip
    /// sends the unlock before the process ends. This is the only call of `SessionLock::unlock`.
    fn unlock(mut self, _granted: Granted) -> Result<(), String> {
        let client = &mut self.client;
        let Some(lock) = client.app.lock.as_ref() else {
            return Err("the session is not locked".to_string());
        };
        lock.session_lock.unlock();
        client.queue.roundtrip(&mut client.app).map(|_| ()).map_err(|e| format!("the Wayland display failed: {e}"))
    }

    fn render_scale(&self, scale: f32) -> f32 {
        buffer_scale(scale) as f32
    }

    fn open(&mut self, desc: &SurfaceDesc) -> Result<SurfaceId, String> {
        // The lock screen is the lock surface of its output, which `connect_lock` made (ADR 0117).
        if desc.anchor == kachel_ir::Anchor::Lock {
            return self.open_lock(desc);
        }
        // Popups are `xdg_popup` surfaces of their parent (#119); bars and panels are layer surfaces (ADR 0073).
        if let Some(popup) = &desc.popup {
            return self.open_popup(desc, popup);
        }
        if let Some(window) = &desc.window {
            return self.open_window(desc, window);
        }
        let client = &mut self.client;
        let Some(output) = client.app.output_named(&desc.output) else {
            return Err(format!("there is no output `{}` on the Wayland display", desc.output));
        };
        let qh = client.queue.handle();
        let Some(layer_shell) = client.app.layer_shell.as_ref() else {
            return Err("the compositor has no layer shell: bars cannot open".to_string());
        };
        let surface = client.app.compositor.create_surface(&qh);
        surface.set_buffer_scale(buffer_scale(desc.scale));
        let (layer, namespace) = if desc.anchor == Anchor::All && desc.panel.is_none() {
            (Layer::Background, BACKGROUND_NAMESPACE)
        } else {
            (Layer::Top, NAMESPACE)
        };
        let layer = layer_shell.create_layer_surface(&qh, surface, layer, Some(namespace), Some(&output));
        apply(&layer, &client.app.compositor, &layout_of(desc));
        // The first commit has no buffer: the compositor answers with the configure that allows the first frame.
        layer.commit();
        client.next += 1;
        let id = SurfaceId(client.next);
        client.app.bars.push(Bar {
            gpu: None,
            id,
            role: Role::Layer(layer),
            keys: keys_of(desc),
            size: (desc.width, desc.height),
            margin: 0.0,
            windowed: false,
            asked: layout_of(desc).size,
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
        let client = &mut self.client;
        let Some(bar) = client.app.bars.iter_mut().find(|bar| bar.id == id) else {
            return false;
        };
        // A window keeps the size the compositor gave it (ADR 0099). All of this is sent with the next frame.
        if let (Role::Window { window, .. }, Some(shown)) = (&bar.role, &desc.window) {
            describe(window, shown);
            bar.wl_surface().set_buffer_scale(buffer_scale(desc.scale));
            return true;
        }
        // A lock surface keeps the size of its output; the scale goes with the next frame, as for the bars.
        if let Role::Lock { scale, .. } = &mut bar.role {
            *scale = buffer_scale(desc.scale);
            return true;
        }
        // A bar or a background follows its output: the compositor gives its size with a configure. The scale is sent
        // with the next frame, whose buffer has it: the last buffer need not be a multiple of it.
        if desc.panel.is_none() {
            bar.wl_surface().set_buffer_scale(buffer_scale(desc.scale));
            return true;
        }
        let Role::Layer(layer) = &bar.role else {
            return false;
        };
        let layout = layout_of(desc);
        apply(layer, &client.app.compositor, &layout);
        layer.commit();
        // After the commit, so that it is sent with the next frame, as above.
        layer.wl_surface().set_buffer_scale(buffer_scale(desc.scale));
        // niri sends a configure only when the size changes. A change of margin, zone or keyboard mode alone is answered by
        // nothing, so the panel waits only for a new size and stays drawn otherwise, with the size the compositor gave.
        if resize_waits_for_configure(bar.asked, layout.size) {
            bar.size = (desc.width, desc.height);
            bar.configured = false;
        }
        bar.asked = layout.size;
        bar.keys = keys_of(desc);
        let _ = client.conn.flush();
        true
    }

    /// A bar moves to another edge (ADR 0120): the layer surface is anchored to the edges that a bar of that edge gets when it
    /// opens, the size and the exclusive zone stay, and the commit sends it. A bar that is not configured yet is moved as
    /// well: its first configure comes for the anchor it has then.
    fn move_bar(&mut self, id: SurfaceId, desc: &SurfaceDesc) -> bool {
        let client = &mut self.client;
        let Some(bar) = client.app.bars.iter().find(|bar| bar.id == id) else {
            return false;
        };
        let Role::Layer(layer) = &bar.role else {
            return false;
        };
        layer.set_anchor(layout_of(desc).anchor);
        layer.commit();
        let _ = client.conn.flush();
        true
    }

    fn free_layers(&mut self) {
        kachel_render::free_layers();
    }

    fn close(&mut self, id: SurfaceId) {
        let client = &mut self.client;
        // The GPU surface goes before the layer surface it is drawn on (ADR 0063).
        for bar in client.app.bars.iter_mut().filter(|bar| bar.id == id) {
            bar.gpu = None;
        }
        let lender = client.app.bars.iter().find(|bar| bar.id == id).and_then(Bar::grab_parent);
        // A lock surface stays on the screen while the session is locked: its black frame comes back (ADR 0117).
        let lock_surface = client.app.bars.iter().find(|bar| bar.id == id).and_then(|bar| match &bar.role {
            Role::Lock { surface, .. } => Some(surface.wl_surface().clone()),
            _ => None,
        });
        client.app.bars.retain(|bar| bar.id != id);
        if let Some(surface) = lock_surface {
            client.app.black_again(&surface);
        }
        if let Some(lender) = lender {
            client.end_loan(lender);
        }
        let _ = client.conn.flush();
    }

    fn ready(&self, id: SurfaceId) -> Option<(f32, f32)> {
        let bar = self.client.app.bars.iter().find(|bar| bar.id == id)?;
        (bar.configured && !bar.frame_pending && !bar.closed).then_some(bar.size)
    }

    fn window_scale(&self, id: SurfaceId) -> Option<f32> {
        match self.client.app.bars.iter().find(|bar| bar.id == id)?.role {
            Role::Window { scale, .. } => scale.map(|scale| scale as f32),
            _ => None,
        }
    }

    fn present(&mut self, id: SurfaceId, list: &DrawList, fonts: &mut FontSystem) -> Result<bool, RenderError> {
        self.present_gpu(id, list, fonts)
    }

    fn take_events(&mut self) -> Vec<BackendEvent> {
        std::mem::take(&mut self.client.app.events)
    }

    fn copy(&mut self, text: String) {
        let qh = self.client.queue.handle();
        self.client.app.copy(text, &qh);
        self.client.flush();
    }

    fn paste(&mut self) -> Paste {
        let paste = self.client.app.paste();
        self.client.flush();
        paste
    }

    fn activation_token(&mut self) -> Token {
        let qh = self.client.queue.handle();
        let token = self.client.app.activation_token(&qh);
        self.client.flush();
        token
    }

    fn paces_frames(&self) -> bool {
        true
    }

    fn rasters_on_worker(&self) -> bool {
        true
    }
}

impl WaylandBackend {
    /// Draws the list on the GPU onto the bar's surface (ADR 0063). The GPU and the surface are made on the first frame;
    /// the surface is configured for the pixel size of the list. The frame callback is requested before the present,
    /// which commits the surface. Ok(false) when the surface has no texture this time (the damage stays).
    fn present_gpu(&mut self, id: SurfaceId, list: &DrawList, fonts: &mut FontSystem) -> Result<bool, RenderError> {
        let client = &mut self.client;
        let qh = client.queue.handle();
        let conn = client.conn.clone();
        let display = client.conn.backend().display_ptr().cast::<c_void>();
        let Some(bar) = client.app.bars.iter_mut().find(|bar| bar.id == id) else {
            return Ok(true);
        };
        let wl: wl_surface::WlSurface = bar.wl_surface().clone();
        let window = wl.id().as_ptr().cast::<c_void>();
        let (width, height) = (list.width, list.height);
        // A lock surface: its frame must have the configured size times its scale, or the compositor ends the client. A frame
        // that does not fit waits (the damage stays) for the configure that comes.
        let lock_scale = match &bar.role {
            Role::Lock { scale, .. } => Some(*scale),
            _ => None,
        };
        if let Some(scale) = lock_scale {
            if !frame_fits((width, height), (bar.size.0 as u32, bar.size.1 as u32), scale) {
                return Ok(false);
            }
        }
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
                // The scale goes with the frame that has it (ADR 0032): the black frame of a lock surface is at scale 1.
                if let Some(scale) = lock_scale {
                    wl.set_buffer_scale(scale);
                }
                wl.frame(&qh, FrameCallbackData(wl.clone()));
                gpu.present(texture);
                Ok(true)
            },
        )?;
        if presented {
            bar.frame_pending = true;
            client.app.lock_shown(id);
        }
        let _ = conn.flush();
        Ok(presented)
    }
}

impl WaylandBackend {
    /// Opens a window as an `xdg_toplevel` (ADR 0099), and asks for the decorations of the compositor where it offers them. Its
    /// first configure gives its size, or leaves it to the size of `desc`. Without an `xdg_wm_base` the window is refused.
    fn open_window(&mut self, desc: &SurfaceDesc, shown: &WindowDesc) -> Result<SurfaceId, String> {
        let Client { conn, queue, app, next } = &mut self.client;
        let qh = queue.handle();
        let Some(shell) = app.xdg_shell.as_ref() else {
            return Err("the compositor has no xdg_wm_base: windows cannot be shown".to_string());
        };
        // The surface starts at the scale of its bar's output: the client is told when the compositor wants another one.
        let scale = buffer_scale(desc.scale);
        let surface = app.compositor.create_surface_with_data(&qh, None, scale, ());
        surface.set_buffer_scale(scale);
        let window = shell.create_window(surface, WindowDecorations::RequestServer, &qh);
        describe(&window, shown);
        window.commit();
        *next += 1;
        let id = SurfaceId(*next);
        let size = (desc.width, desc.height);
        app.bars.push(Bar {
            gpu: None,
            id,
            keys: Keys::Other,
            role: Role::Window { window, own_size: size, scale: None },
            size,
            margin: 0.0,
            windowed: false,
            asked: (0, 0),
            configured: false,
            frame_pending: false,
            closed: false,
        });
        let _ = conn.flush();
        Ok(id)
    }

    /// Opens a popup as an `xdg_popup` (#119): its parent is the layer surface it is anchored to, or the window or the popup it
    /// is a popup of. The positioner comes from the desc (`positioner_params`). The popup takes its grab, with the serial of the last
    /// press or key, when it asks for one and every popup above it is grabbed (ADR 0072 point 8). The grab is requested
    /// before the first commit. Without an `xdg_wm_base` the popup is refused.
    fn open_popup(&mut self, desc: &SurfaceDesc, popup: &PopupDesc) -> Result<SurfaceId, String> {
        if popup.grab {
            self.client.focus_for_grab(popup.parent);
        }
        let Client { conn, queue, app, next } = &mut self.client;
        let qh = queue.handle();
        let Some(xdg) = app.xdg_shell.as_ref().map(XdgShell::xdg_wm_base) else {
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
            Role::Layer(_) | Role::Window { .. } => true,
            Role::Popup { grabbed, .. } => *grabbed,
            Role::Lock { .. } => return Err("the lock screen has no popups".to_string()),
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
            Role::Window { window, .. } => {
                Popup::from_surface(Some(window.xdg_surface()), &positioner, &qh, surface, &wm5)
                    .map_err(|e| format!("the popup cannot be made: {e}"))?
            }
            Role::Popup { popup: outer, .. } => {
                Popup::from_surface(Some(outer.xdg_surface()), &positioner, &qh, surface, &wm5)
                    .map_err(|e| format!("the popup cannot be made: {e}"))?
            }
            Role::Lock { .. } => return Err("the lock screen has no popups".to_string()),
        };
        let mut grabbed = false;
        if popup.grab && parent_grabbed {
            if let (Some(seat), Some(serial)) = (app.seat.as_ref(), app.input_serial) {
                made.xdg_popup().grab(seat, serial);
                grabbed = true;
            }
        }
        if popup.margin > 0.0 {
            set_margin(&made, &app.compositor, popup.margin, (desc.width, desc.height));
        }
        made.wl_surface().commit();
        *next += 1;
        let id = SurfaceId(*next);
        app.bars.push(Bar {
            gpu: None,
            id,
            role: Role::Popup { popup: made, grabbed, parent: popup.parent },
            keys: Keys::Other,
            size: (desc.width, desc.height),
            margin: popup.margin,
            windowed: popup.margin > 0.0,
            asked: (desc.width.round().max(0.0) as u32, desc.height.round().max(0.0) as u32),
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
        let Client { conn, app, next, .. } = &mut self.client;
        let Some(xdg) = app.xdg_shell.as_ref().map(XdgShell::xdg_wm_base) else {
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
        // The window geometry and the input region follow the content and its margin (ADR 0083, point 3). Without a
        // margin now or before, they are not touched.
        if popup.margin > 0.0 || bar.windowed {
            bar.windowed = true;
            set_margin(own, &app.compositor, popup.margin, (desc.width, desc.height));
        }
        // Sent with the next frame, whose buffer has this scale.
        own.wl_surface().set_buffer_scale(buffer_scale(desc.scale));
        bar.margin = popup.margin;
        bar.size = (desc.width, desc.height);
        bar.configured = false;
        let _ = conn.flush();
        true
    }
}

/// Tells the compositor the title, the app id and the smallest size of `window` (ADR 0099); the last takes a commit.
fn describe(window: &Window, shown: &WindowDesc) {
    window.set_title(shown.title.clone());
    window.set_app_id(shown.app_id.clone());
    let (width, height) = shown.min;
    window.set_min_size(Some((width.ceil() as u32, height.ceil() as u32)));
}

/// Sets the window geometry and the input region of a popup's surface for its margin `m` (ADR 0083, point 3): the
/// content, `size` in logical pixels, is the window at (`m`, `m`) of the surface, and the input region is the content's
/// rectangle, so that a press in the margin goes to what lies below the popup. Called with 0 once a margin
/// went away, which sets both to the whole surface. A popup without a margin never gets these requests.
fn set_margin(popup: &Popup, compositor: &CompositorState, m: f32, size: (f32, f32)) {
    let m = m.round() as i32;
    let (w, h) = ((size.0.round() as i32).max(1), (size.1.round() as i32).max(1));
    popup.xdg_surface().set_window_geometry(m, m, w, h);
    match Region::new(compositor) {
        Ok(region) => {
            region.add(m, m, w, h);
            popup.wl_surface().set_input_region(Some(region.wl_region()));
        }
        Err(_) => popup.wl_surface().set_input_region(None),
    }
}

/// Whether a resize of a layer surface that was asked for `last` and is now asked for `next` (both rounded sizes) waits for
/// a configure. Only the sizes asked count: the size the compositor gave does not, since the compositor answers the same
/// ask with nothing (#182).
fn resize_waits_for_configure(last: (u32, u32), next: (u32, u32)) -> bool {
    last != next
}

/// Sets the requests of the positioner of `popup` for a popup of `size` (#119): its size, its anchor rectangle with the gap
/// (`anchor_rect`), and the anchor, gravity and constraint adjustment of `positioner_params`. No offset is set.
fn configure_positioner(positioner: &XdgPositioner, popup: &PopupDesc, size: (f32, f32)) {
    let (anchor, gravity, adjustment) = positioner_params(popup);
    let (x, y, w, h) = anchor_rect(popup);
    positioner.set_size((size.0.round() as i32).max(1), (size.1.round() as i32).max(1));
    positioner.set_anchor_rect(x, y, w, h);
    positioner.set_anchor(anchor);
    positioner.set_gravity(gravity);
    positioner.set_constraint_adjustment(adjustment);
}

#[cfg(test)]
mod tests {
    use super::{buffer_scale, resize_waits_for_configure};

    #[test]
    fn a_resize_to_the_same_size_does_not_wait_for_a_configure() {
        // A margin, zone or keyboard mode change keeps the size asked for: niri sends no configure, so none is waited for.
        assert!(!resize_waits_for_configure((300, 40), (300, 40)));
    }

    #[test]
    fn a_resize_to_another_size_waits_for_a_configure() {
        assert!(resize_waits_for_configure((300, 40), (300, 41)));
        assert!(resize_waits_for_configure((300, 40), (0, 40)));
    }

    #[test]
    fn a_size_the_compositor_gave_otherwise_does_not_make_the_same_ask_wait() {
        // The compositor gave 320 x 40 for an ask of 300 x 40; asking 300 x 40 again changes nothing asked, so no wait.
        // The given size is not an input of the decision: only the asks are compared.
        assert!(!resize_waits_for_configure((300, 40), (300, 40)));
    }

    #[test]
    fn a_fractional_scale_is_rendered_at_the_next_whole_number() {
        assert_eq!(buffer_scale(1.0), 1);
        assert_eq!(buffer_scale(1.25), 2);
        assert_eq!(buffer_scale(1.5), 2);
        assert_eq!(buffer_scale(2.0), 2);
        assert_eq!(buffer_scale(0.5), 1);
    }
}
