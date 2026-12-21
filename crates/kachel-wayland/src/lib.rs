//! The Wayland surface backend (SPEC 10.5, 10.6, ADR 0032): each bar is a layer-shell surface on its output, rendered by the
//! same renderer as `kachel render` into a `wl_shm` buffer. Frames are paced by the frame callback; the connection is a
//! source of the event loop, so an idle shell does not wake up. The client is pure Rust (wayland-client, sctk); no
//! libwayland is needed.

mod app;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::rc::Rc;

use app::{App, Bar};
use calloop::generic::Generic;
use calloop::{Interest, Mode, PostAction};
use kachel_ir::{Anchor, Runtime};
use kachel_render::{rgba_to_argb8888_in_place, DrawList, FontSystem, RenderError};
use kachel_ui::{BackendEvent, SurfaceBackend, SurfaceDesc, SurfaceId};
use niri_ipc::Output;
use smithay_client_toolkit::compositor::{CompositorState, FrameCallbackData};
use smithay_client_toolkit::output::OutputState;
use smithay_client_toolkit::registry::RegistryState;
use smithay_client_toolkit::seat::SeatState;
use smithay_client_toolkit::shell::wlr_layer::{Anchor as EdgeAnchor, KeyboardInteractivity, Layer, LayerShell};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shm::slot::SlotPool;
use smithay_client_toolkit::shm::Shm;
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::{wl_shm, wl_surface};
use wayland_client::{Connection, EventQueue};

/// The size of the shared memory pool at the start; it grows with the buffers.
const POOL_BYTES: usize = 1 << 20;

/// The namespace of the layer surfaces: a compositor may use it for its rules.
const NAMESPACE: &str = "kachel";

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

impl WaylandBackend {
    /// Connects to the display named by `$WAYLAND_DISPLAY` and binds the globals the backend needs: the compositor, the
    /// layer shell, `wl_shm`, the seats and the outputs. The outputs are known when this returns. Errors are the text of
    /// E0016.
    pub fn connect() -> Result<WaylandBackend, String> {
        let conn = Connection::connect_to_env().map_err(|e| format!("there is no Wayland display: {e}"))?;
        let (globals, mut queue) =
            registry_queue_init::<App>(&conn).map_err(|e| format!("the Wayland display failed: {e}"))?;
        let qh = queue.handle();
        let missing = |what: &str| format!("the Wayland display has no {what}");
        let compositor = CompositorState::bind(&globals, &qh).map_err(|_| missing("wl_compositor"))?;
        let layer_shell = LayerShell::bind(&globals, &qh).map_err(|_| missing("layer shell (zwlr_layer_shell_v1)"))?;
        let shm = Shm::bind(&globals, &qh).map_err(|_| missing("wl_shm"))?;
        let pool = SlotPool::new(POOL_BYTES, &shm).map_err(|e| format!("cannot create the shared memory pool: {e}"))?;
        let mut app = App {
            registry_state: RegistryState::new(&globals),
            output_state: OutputState::new(&globals, &qh),
            seat_state: SeatState::new(&globals, &qh),
            compositor,
            layer_shell,
            shm,
            pool,
            pointer: None,
            bars: Vec::new(),
            events: Vec::new(),
        };
        // The first roundtrip gets the outputs and seats; the second gets the names and sizes that xdg-output sends after them.
        for _ in 0..2 {
            queue.roundtrip(&mut app).map_err(|e| format!("the Wayland display failed: {e}"))?;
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
        let mut client = self.client.borrow_mut();
        let Some(output) = client.app.output_named(&desc.output) else {
            return Err(format!("there is no output `{}` on the Wayland display", desc.output));
        };
        let qh = client.queue.handle();
        let surface = client.app.compositor.create_surface(&qh);
        surface.set_buffer_scale(buffer_scale(desc.scale));
        let layer =
            client.app.layer_shell.create_layer_surface(&qh, surface, Layer::Top, Some(NAMESPACE), Some(&output));
        let edge = match desc.anchor {
            Anchor::Top => EdgeAnchor::TOP,
            Anchor::Bottom => EdgeAnchor::BOTTOM,
        };
        // Full width of the output (width 0, anchored left and right), the height of the bar, and its space reserved.
        layer.set_anchor(edge | EdgeAnchor::LEFT | EdgeAnchor::RIGHT);
        layer.set_size(0, desc.height.round().max(0.0) as u32);
        layer.set_exclusive_zone(desc.height.round() as i32);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        // The first commit has no buffer: the compositor answers with the configure that allows the first frame.
        layer.commit();
        client.next += 1;
        let id = SurfaceId(client.next);
        client.app.bars.push(Bar {
            id,
            output: desc.output.clone(),
            layer,
            size: (desc.width, desc.height),
            configured: false,
            frame_pending: false,
            closed: false,
        });
        let _ = client.conn.flush();
        Ok(id)
    }

    fn close(&mut self, id: SurfaceId) {
        let mut client = self.client.borrow_mut();
        client.app.bars.retain(|bar| bar.id != id);
        let _ = client.conn.flush();
    }

    fn ready(&self, id: SurfaceId) -> Option<(f32, f32)> {
        let mut client = self.client.borrow_mut();
        let bar = client.bar(id)?;
        (bar.configured && !bar.frame_pending && !bar.closed).then_some(bar.size)
    }

    fn present(&mut self, id: SurfaceId, list: &DrawList, fonts: &mut FontSystem) -> Result<(), RenderError> {
        let frame = kachel_render::render(list, fonts)?;
        let mut client = self.client.borrow_mut();
        let qh = client.queue.handle();
        let conn = client.conn.clone();
        let app = &mut client.app;
        let Some(bar) = app.bars.iter_mut().find(|bar| bar.id == id) else {
            return Ok(());
        };
        let (width, height) = (frame.width as i32, frame.height as i32);
        let stride = width * 4;
        let (buffer, canvas) = match app.pool.create_buffer(width, height, stride, wl_shm::Format::Argb8888) {
            Ok(buffer) => buffer,
            Err(e) => {
                eprintln!("error[E0016]: cannot create a buffer for the bar of {}: {e}", bar.output);
                return Ok(());
            }
        };
        let pixels = &frame.pixels[..];
        canvas[..pixels.len()].copy_from_slice(pixels);
        rgba_to_argb8888_in_place(&mut canvas[..pixels.len()]);
        let wl: &wl_surface::WlSurface = bar.layer.wl_surface();
        wl.damage_buffer(0, 0, width, height);
        wl.frame(&qh, FrameCallbackData(wl.clone()));
        if buffer.attach_to(wl).is_err() {
            eprintln!("error[E0016]: cannot attach the buffer of the bar of {}", bar.output);
            return Ok(());
        }
        bar.layer.commit();
        bar.frame_pending = true;
        let _ = conn.flush();
        Ok(())
    }

    fn take_events(&mut self) -> Vec<BackendEvent> {
        std::mem::take(&mut self.client.borrow_mut().app.events)
    }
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
