//! The session lock (ext-session-lock, ADR 0117, #307): one lock surface per output, a black frame on each until a bar draws
//! on it, and the unlock. The lock surfaces are owned by the `LockScreen` of their output, so a bar that closes never takes
//! one off the screen. Only `unlock` calls `SessionLock::unlock`, and it takes the `kachel_lock::Granted` that the check made.

use crate::app::{App, Bar, Keys, Role};
use crate::{buffer_scale, fatal, BackendError, Client, WaylandBackend};
use kachel_lock::Granted;
use kachel_ui::{SurfaceDesc, SurfaceId};
use smithay_client_toolkit::session_lock::{
    SessionLock, SessionLockHandler, SessionLockSurface, SessionLockSurfaceConfigure,
};
use smithay_client_toolkit::shm::slot::{Buffer, SlotPool};
use wayland_client::protocol::{wl_buffer, wl_output, wl_shm, wl_surface};
use wayland_client::{Connection, QueueHandle};

/// The bytes of the pool that the black frames start with. Enough for a first frame; the pool grows for a larger output.
const POOL_START: usize = 64 * 1024;

/// Why `kachel lock` could not hold the session (E0520 names the first two; the third is a `finished` after `locked`).
#[derive(Debug)]
pub enum LockError {
    /// The display cannot be reached or used, or the client's libraries cannot be loaded (the text is the message).
    Backend(BackendError),
    /// The compositor has no `ext_session_lock_manager_v1`: it does not let a program lock.
    Unsupported,
    /// The compositor ended the lock before it was locked: another program holds it.
    Taken,
}

impl LockError {
    /// The error of a connection that does not lock: a lock error here is a display error with its text.
    pub(crate) fn into_backend(self) -> BackendError {
        match self {
            LockError::Backend(error) => error,
            LockError::Unsupported => {
                BackendError::Display("the compositor has no ext_session_lock_manager_v1".to_string())
            }
            LockError::Taken => BackendError::Display("another program holds the session lock".to_string()),
        }
    }
}

impl std::fmt::Display for LockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LockError::Backend(BackendError::Display(text) | BackendError::Library(text)) => f.write_str(text),
            LockError::Unsupported => {
                f.write_str("the compositor does not let this program lock: no session lock protocol")
            }
            LockError::Taken => {
                f.write_str("the compositor does not let this program lock: another program holds the lock")
            }
        }
    }
}

/// The session lock of a run: the lock, its pool for the black frames, whether `locked` or `finished` came, and one screen
/// per output.
pub(crate) struct LockState {
    pub(crate) session_lock: SessionLock,
    pub(crate) pool: SlotPool,
    pub(crate) locked: bool,
    pub(crate) finished: bool,
    pub(crate) screens: Vec<LockScreen>,
}

/// The lock surface of an output. The screen owns the surface for as long as the output exists.
pub(crate) struct LockScreen {
    pub(crate) output: wl_output::WlOutput,
    pub(crate) surface: SessionLockSurface,
    /// The logical size the compositor configured the surface with.
    pub(crate) size: Option<(u32, u32)>,
    /// The black frame on the surface while no bar draws on it. It lives as long as the surface shows it: dropping it first
    /// would leave the surface without a buffer.
    pub(crate) black: Option<Buffer>,
}

/// Whether the interface `interface` is among the globals `names` of the display.
pub(crate) fn has_global(names: &[String], interface: &str) -> bool {
    names.iter().any(|name| name == interface)
}

/// Whether a frame of `pixels` fits a surface configured at `configured` (logical pixels) with buffer scale `scale`. The
/// protocol ends the client when a committed buffer has another size than the last configure, so a frame that does not fit
/// waits.
pub(crate) fn frame_fits(pixels: (u32, u32), configured: (u32, u32), scale: i32) -> bool {
    let scale = scale.max(1) as u32;
    pixels == (configured.0 * scale, configured.1 * scale)
}

/// Gives the surface of `screen` a black frame of `size` at buffer scale 1 and commits it. The buffer is opaque (XRGB,
/// zero bytes), so the output shows black, not the content below.
fn paint_black(pool: &mut SlotPool, screen: &mut LockScreen, size: (u32, u32)) -> Result<(), String> {
    let (width, height) = (size.0 as i32, size.1 as i32);
    let (buffer, canvas) =
        pool.create_buffer(width, height, width * 4, wl_shm::Format::Xrgb8888).map_err(|e| e.to_string())?;
    canvas.fill(0);
    let surface = screen.surface.wl_surface();
    surface.set_buffer_scale(1);
    surface.attach(Some(buffer.wl_buffer()), 0, 0);
    surface.damage_buffer(0, 0, width, height);
    surface.commit();
    // Replaced after the attach: the surface never has no buffer in between.
    screen.black = Some(buffer);
    Ok(())
}

impl App {
    /// Makes the lock surface of `output`, if the session is locked and the output has none yet (ADR 0117). Its size
    /// comes with the configure.
    pub(crate) fn make_lock_screen(&mut self, output: &wl_output::WlOutput, qh: &QueueHandle<Self>) {
        let Some(lock) = self.lock.as_mut() else {
            return;
        };
        if lock.screens.iter().any(|screen| &screen.output == output) {
            return;
        }
        let surface = self.compositor.create_surface(qh);
        let surface = lock.session_lock.create_lock_surface(surface, output, qh);
        lock.screens.push(LockScreen { output: output.clone(), surface, size: None, black: None });
    }

    /// Paints the black frame again on the lock surface `surface` when its bar closes, if the screen still exists and has a
    /// size. Never leaves the surface without a buffer.
    pub(crate) fn black_again(&mut self, surface: &wl_surface::WlSurface) {
        let Some(lock) = self.lock.as_mut() else {
            return;
        };
        let LockState { pool, screens, .. } = lock;
        if let Some(screen) = screens.iter_mut().find(|screen| screen.surface.wl_surface() == surface) {
            if let Some(size) = screen.size {
                if let Err(message) = paint_black(pool, screen, size) {
                    fatal(&format!("the lock screen cannot be painted: {message}"));
                }
            }
        }
    }
}

impl SessionLockHandler for App {
    fn locked(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        if let Some(lock) = self.lock.as_mut() {
            lock.locked = true;
        }
    }

    fn finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        let Some(lock) = self.lock.as_mut() else {
            return;
        };
        if lock.locked {
            // The session stays locked: nothing unlocks it, and the compositor has the lock until it ends it.
            eprintln!(
                "error[E0520]: the compositor does not let this program lock: the lock was ended by the compositor"
            );
            std::process::exit(1);
        }
        lock.finished = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: SessionLockSurface,
        configure: SessionLockSurfaceConfigure,
        _: u32,
    ) {
        // sctk acknowledges the configure itself before it gets here (its `dispatch.rs`).
        let wl = surface.wl_surface().clone();
        let (w, h) = configure.new_size;
        let Some(lock) = self.lock.as_mut() else {
            return;
        };
        let Some(index) = lock.screens.iter().position(|screen| screen.surface.wl_surface() == &wl) else {
            return;
        };
        // A zero size lets the client pick it: the logical size of the output does.
        let size = if w > 0 && h > 0 {
            (w, h)
        } else {
            let output = lock.screens[index].output.clone();
            match self.output_state.info(&output).and_then(|info| info.logical_size) {
                Some((w, h)) if w > 0 && h > 0 => (w as u32, h as u32),
                _ => return,
            }
        };
        let Some(lock) = self.lock.as_mut() else {
            return;
        };
        let LockState { pool, screens, .. } = lock;
        let screen = &mut screens[index];
        screen.size = Some(size);
        // A bar that draws on the surface takes the size; its next frame is the commit (nothing is committed here).
        if let Some(bar) = self
            .bars
            .iter_mut()
            .find(|bar| matches!(&bar.role, Role::Lock { surface, .. } if surface.wl_surface() == &wl))
        {
            bar.size = (size.0 as f32, size.1 as f32);
            bar.configured = true;
            return;
        }
        if let Err(message) = paint_black(pool, screen, size) {
            fatal(&format!("the lock screen cannot be painted: {message}"));
        }
    }
}

// The buffers send `release` only; nothing waits for it, as in sctk's session lock example.
wayland_client::delegate_noop!(App: ignore wl_buffer::WlBuffer);

impl smithay_client_toolkit::shm::ShmHandler for App {
    fn shm_state(&mut self) -> &mut smithay_client_toolkit::shm::Shm {
        // Only `connect_lock` binds wl_shm, and nothing else asks for it.
        self.shm.as_mut().expect("the session lock binds wl_shm")
    }
}

impl WaylandBackend {
    /// Connects to the display and locks the session: one lock surface per output, and the call returns once the compositor
    /// says `locked` (ADR 0117). The compositor may take as long as it needs; there is no timeout. A display without the session
    /// lock protocol is `Unsupported`, and a lock the compositor ends before `locked` is `Taken`.
    pub fn connect_lock() -> Result<WaylandBackend, LockError> {
        let mut backend = WaylandBackend::connect_display(true)?;
        let Client { conn, queue, app, .. } = &mut backend.client;
        let qh = queue.handle();
        let state = app.session_lock_state.as_ref().ok_or(LockError::Unsupported)?;
        let shm = app.shm.as_ref().ok_or_else(|| {
            LockError::Backend(BackendError::Display("the Wayland display has no wl_shm".to_string()))
        })?;
        let pool = SlotPool::new(POOL_START, shm).map_err(|e| {
            LockError::Backend(BackendError::Display(format!("the lock cannot get shared memory: {e}")))
        })?;
        // The request comes last: what fails before it leaves the session open, what fails after it leaves a locked session
        // without a lock screen.
        let session_lock = state.lock(&qh).map_err(|_| LockError::Unsupported)?;
        app.lock = Some(LockState { session_lock, pool, locked: false, finished: false, screens: Vec::new() });
        let outputs: Vec<wl_output::WlOutput> = app.output_state.outputs().collect();
        for output in &outputs {
            app.make_lock_screen(output, &qh);
        }
        conn.flush()
            .map_err(|e| LockError::Backend(BackendError::Display(format!("the Wayland display failed: {e}"))))?;
        loop {
            let Some(lock) = app.lock.as_ref() else {
                return Err(LockError::Unsupported);
            };
            if lock.locked {
                break;
            }
            if lock.finished {
                return Err(LockError::Taken);
            }
            queue
                .blocking_dispatch(app)
                .map_err(|e| LockError::Backend(BackendError::Display(format!("the Wayland display failed: {e}"))))?;
        }
        app.events.clear();
        Ok(backend)
    }

    /// Unlocks the session and ends this connection's lock. Only a `Granted` from `kachel_lock` gets here, and the roundtrip
    /// sends the unlock before the process ends. This is the only call of `SessionLock::unlock`.
    pub fn unlock(mut self, _granted: Granted) -> Result<(), String> {
        let client = &mut self.client;
        let Some(lock) = client.app.lock.as_ref() else {
            return Err("the session is not locked".to_string());
        };
        lock.session_lock.unlock();
        client.queue.roundtrip(&mut client.app).map(|_| ()).map_err(|e| format!("the Wayland display failed: {e}"))
    }

    /// Opens the lock surface of `desc.output` as a bar (ADR 0117). Nothing is committed here: the first frame of the GPU, or
    /// the black frame, is the first commit. The bar is configured at once when the compositor has configured the surface.
    pub(crate) fn open_lock(&mut self, desc: &SurfaceDesc) -> Result<SurfaceId, String> {
        let client = &mut self.client;
        let Some(output) = client.app.output_named(&desc.output) else {
            return Err(format!("there is no output `{}` on the Wayland display", desc.output));
        };
        let Some(lock) = client.app.lock.as_ref() else {
            return Err("the session is not locked: a lock screen opens only with `kachel lock`".to_string());
        };
        let Some(screen) = lock.screens.iter().find(|screen| screen.output == output) else {
            return Err(format!("there is no lock screen for output `{}`", desc.output));
        };
        let surface = screen.surface.clone();
        let configured = screen.size;
        let size = configured.map_or((desc.width, desc.height), |(w, h)| (w as f32, h as f32));
        client.next += 1;
        let id = SurfaceId(client.next);
        client.app.bars.push(Bar {
            gpu: None,
            id,
            role: Role::Lock { surface, scale: buffer_scale(desc.scale) },
            keys: Keys::Other,
            size,
            margin: 0.0,
            windowed: false,
            asked: (0, 0),
            configured: configured.is_some(),
            frame_pending: false,
            closed: false,
        });
        let _ = client.conn.flush();
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::{frame_fits, has_global};

    #[test]
    fn the_session_lock_global_is_found_by_its_interface_name() {
        let names = ["wl_compositor", "ext_session_lock_manager_v1", "wl_shm"].map(String::from);
        assert!(has_global(&names, "ext_session_lock_manager_v1"));
        assert!(!has_global(&names[..1], "ext_session_lock_manager_v1"));
        assert!(!has_global(&[], "ext_session_lock_manager_v1"));
    }

    #[test]
    fn a_frame_fits_the_configured_size_times_the_buffer_scale() {
        // A 1920x1080 output at scale 1 and at scale 2 (the frame has 3840x2160 pixels).
        assert!(frame_fits((1920, 1080), (1920, 1080), 1));
        assert!(frame_fits((3840, 2160), (1920, 1080), 2));
        // A frame of the old size after a new configure waits.
        assert!(!frame_fits((1920, 1080), (2560, 1440), 1));
        assert!(!frame_fits((1920, 1080), (1920, 1080), 2));
        // A scale below 1 is taken as 1.
        assert!(frame_fits((1920, 1080), (1920, 1080), 0));
    }
}
