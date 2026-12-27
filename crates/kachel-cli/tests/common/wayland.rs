//! What the sway and the nested-niri tests share: the child processes, the waits, the inspector and the screenshots (ADR 0032,
//! #260). Each test binary includes `common`, and not every test uses every item.
#![allow(dead_code)]

use std::fs::{self, File};
use std::io::Write;
use std::os::fd::{AsFd, FromRawFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command};
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::Value as Json;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_buffer, wl_compositor, wl_pointer, wl_registry, wl_shm, wl_shm_pool, wl_surface};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;
use wayland_protocols::xdg::shell::client::xdg_surface::XdgSurface;
use wayland_protocols::xdg::shell::client::xdg_toplevel::XdgToplevel;
use wayland_protocols::xdg::shell::client::xdg_wm_base::XdgWmBase;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1;

use super::lavapipe_icd;

pub const KACHEL: &str = env!("CARGO_BIN_EXE_kachel");

/// `BTN_LEFT`, `BTN_RIGHT` and `BTN_MIDDLE` of linux/input-event-codes.h.
pub const BTN_LEFT: u32 = 0x110;
pub const BTN_RIGHT: u32 = 0x111;
pub const BTN_MIDDLE: u32 = 0x112;

/// The longest a single wait may take.
pub const TIMEOUT: Duration = Duration::from_secs(20);

/// A child process that is killed when it is dropped, so that a failing test leaves nothing running.
pub struct Process(pub Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The names in `dir` that start with `prefix`.
pub fn names_in(dir: &Path, prefix: &str) -> Vec<String> {
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with(prefix))
                .collect()
        })
        .unwrap_or_default()
}

/// Polls `check` every 100 ms until it holds; panics with `what` after `TIMEOUT`.
pub fn wait_for(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !check() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        sleep(Duration::from_millis(100));
    }
}

/// The state of the test's Wayland clients: it sends requests, answers the pings and configures of the toplevels it
/// opens, and handles no other events.
pub struct Nothing;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Nothing {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrVirtualPointerManagerV1, ()> for Nothing {
    fn event(
        _: &mut Self,
        _: &ZwlrVirtualPointerManagerV1,
        _: <ZwlrVirtualPointerManagerV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrVirtualPointerV1, ()> for Nothing {
    fn event(
        _: &mut Self,
        _: &ZwlrVirtualPointerV1,
        _: <ZwlrVirtualPointerV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<XdgWmBase, ()> for Nothing {
    fn event(
        _: &mut Self,
        wm_base: &XdgWmBase,
        event: <XdgWmBase as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wayland_protocols::xdg::shell::client::xdg_wm_base::Event::Ping { serial } = event {
            wm_base.pong(serial);
        }
    }
}

impl Dispatch<XdgSurface, ()> for Nothing {
    fn event(
        _: &mut Self,
        surface: &XdgSurface,
        event: <XdgSurface as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wayland_protocols::xdg::shell::client::xdg_surface::Event::Configure { serial } = event {
            surface.ack_configure(serial);
        }
    }
}

impl Dispatch<XdgToplevel, ()> for Nothing {
    fn event(
        _: &mut Self,
        _: &XdgToplevel,
        _: <XdgToplevel as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<XdgActivationV1, ()> for Nothing {
    fn event(
        _: &mut Self,
        _: &XdgActivationV1,
        _: <XdgActivationV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_compositor::WlCompositor, ()> for Nothing {
    fn event(
        _: &mut Self,
        _: &wl_compositor::WlCompositor,
        _: <wl_compositor::WlCompositor as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_surface::WlSurface, ()> for Nothing {
    fn event(
        _: &mut Self,
        _: &wl_surface::WlSurface,
        _: <wl_surface::WlSurface as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm::WlShm, ()> for Nothing {
    fn event(
        _: &mut Self,
        _: &wl_shm::WlShm,
        _: <wl_shm::WlShm as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for Nothing {
    fn event(
        _: &mut Self,
        _: &wl_shm_pool::WlShmPool,
        _: <wl_shm_pool::WlShmPool as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, ()> for Nothing {
    fn event(
        _: &mut Self,
        _: &wl_buffer::WlBuffer,
        _: <wl_buffer::WlBuffer as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

/// A virtual pointer of sway (wlr-virtual-pointer-unstable-v1). A headless seat has no input device, so it has no pointer
/// until one exists: the virtual pointer gives the seat one, and the bars get the pointer events (ADR 0032).
pub struct VirtualPointer {
    conn: Connection,
    queue: EventQueue<Nothing>,
    state: Nothing,
    pointer: ZwlrVirtualPointerV1,
}

impl VirtualPointer {
    pub fn connect(dir: &Path, display: &str) -> VirtualPointer {
        let stream = UnixStream::connect(dir.join(display)).expect("the display accepts the virtual pointer");
        let conn = Connection::from_socket(stream).expect("the connection to the display is made");
        let (globals, queue) = registry_queue_init::<Nothing>(&conn).expect("the globals are listed");
        let qh = queue.handle();
        let manager: ZwlrVirtualPointerManagerV1 =
            globals.bind(&qh, 1..=2, ()).expect("sway has the virtual pointer manager");
        let pointer = manager.create_virtual_pointer(None, &qh, ());
        let mut virtual_pointer = VirtualPointer { conn, queue, state: Nothing, pointer };
        virtual_pointer.flush();
        virtual_pointer
    }

    pub fn flush(&mut self) {
        self.conn.flush().expect("the requests are sent");
        self.queue.roundtrip(&mut self.state).expect("the roundtrip completes");
    }

    /// Moves the pointer to (x, y) of the output of `size`.
    pub fn move_to(&mut self, x: u32, y: u32, size: (u32, u32)) {
        self.pointer.motion_absolute(0, x, y, size.0, size.1);
        self.pointer.frame();
        self.flush();
    }

    /// A press of the left button.
    pub fn press(&mut self) {
        self.press_button(BTN_LEFT);
    }

    /// A release of the left button.
    pub fn release(&mut self) {
        self.release_button(BTN_LEFT);
    }

    /// A press of `button`, one of `BTN_LEFT`, `BTN_RIGHT` and `BTN_MIDDLE`.
    pub fn press_button(&mut self, button: u32) {
        self.pointer.button(0, button, wl_pointer::ButtonState::Pressed);
        self.pointer.frame();
        self.flush();
    }

    /// A release of `button`, as `press_button` takes it.
    pub fn release_button(&mut self, button: u32) {
        self.pointer.button(0, button, wl_pointer::ButtonState::Released);
        self.pointer.frame();
        self.flush();
    }

    /// A vertical scroll of `dy` logical pixels, positive towards the end, from a finger, which moves the pixels given.
    pub fn scroll_y(&mut self, dy: f64) {
        self.pointer.axis_source(wl_pointer::AxisSource::Finger);
        self.pointer.axis(0, wl_pointer::Axis::VerticalScroll, dy);
        self.pointer.frame();
        self.flush();
    }
}

/// Toplevels of a test client on a compositor (xdg-shell): each has a shm buffer of its own, so that the compositor
/// maps it, and the test can ask the compositor to activate one with a token (xdg-activation, ADR 0103, point 5 and
/// its Details).
pub struct Toplevels {
    conn: Connection,
    queue: EventQueue<Nothing>,
    state: Nothing,
    compositor: wl_compositor::WlCompositor,
    shm: wl_shm::WlShm,
    wm_base: XdgWmBase,
    activation: XdgActivationV1,
    /// The toplevels in the order they were opened, with the objects that must stay alive for them.
    windows: Vec<Window>,
}

/// One toplevel of `Toplevels`: its surface, which activation names, and the objects that show it.
struct Window {
    surface: wl_surface::WlSurface,
    _xdg: XdgSurface,
    _toplevel: XdgToplevel,
    _pool: wl_shm_pool::WlShmPool,
    _buffer: wl_buffer::WlBuffer,
}

impl Toplevels {
    /// A client on the display `display` in `dir`, with the globals it needs; panics when the compositor lacks one.
    pub fn connect(dir: &Path, display: &str) -> Toplevels {
        let stream = UnixStream::connect(dir.join(display)).expect("the display accepts the toplevels");
        let conn = Connection::from_socket(stream).expect("the connection to the display is made");
        let (globals, queue) = registry_queue_init::<Nothing>(&conn).expect("the globals are listed");
        let qh = queue.handle();
        let compositor = globals.bind(&qh, 1..=6, ()).expect("the compositor");
        let shm = globals.bind(&qh, 1..=1, ()).expect("the shm global");
        let wm_base = globals.bind(&qh, 1..=6, ()).expect("the xdg shell");
        let activation = globals.bind(&qh, 1..=1, ()).expect("the xdg activation global");
        let mut toplevels =
            Toplevels { conn, queue, state: Nothing, compositor, shm, wm_base, activation, windows: Vec::new() };
        toplevels.roundtrip();
        toplevels
    }

    /// Sends the requests and handles the answers, until the compositor has answered them.
    pub fn roundtrip(&mut self) {
        self.conn.flush().expect("the requests are sent");
        self.queue.roundtrip(&mut self.state).expect("the roundtrip completes");
    }

    /// Opens a toplevel with `app_id` and maps it with a buffer of 200 by 200 pixels. The compositor focuses it, as it
    /// does any new window; the index of the toplevel is the number of toplevels opened before.
    pub fn open(&mut self, app_id: &str) -> usize {
        let qh = self.queue.handle();
        let surface = self.compositor.create_surface(&qh, ());
        let xdg = self.wm_base.get_xdg_surface(&surface, &qh, ());
        let toplevel = xdg.get_toplevel(&qh, ());
        toplevel.set_app_id(app_id.to_string());
        toplevel.set_title(app_id.to_string());
        // The first configure is answered by the handler of `Nothing`; the buffer goes on with the second commit.
        surface.commit();
        self.roundtrip();
        let (pool, buffer) = self.buffer(200, 200);
        surface.attach(Some(&buffer), 0, 0);
        surface.damage(0, 0, 200, 200);
        surface.commit();
        self.roundtrip();
        self.windows.push(Window { surface, _xdg: xdg, _toplevel: toplevel, _pool: pool, _buffer: buffer });
        self.windows.len() - 1
    }

    /// Asks the compositor to activate the toplevel `window` with `token`, as a program does with a token it was given
    /// (xdg-activation). The request goes out with the next `roundtrip`.
    pub fn activate(&mut self, token: &str, window: usize) {
        self.activation.activate(token.to_string(), &self.windows[window].surface);
    }

    /// A shm pool with one ARGB buffer of `width` by `height` pixels, filled with one colour.
    fn buffer(&self, width: i32, height: i32) -> (wl_shm_pool::WlShmPool, wl_buffer::WlBuffer) {
        let qh = self.queue.handle();
        let stride = width * 4;
        let size = stride * height;
        let fd = unsafe { libc::memfd_create(c"kachel-test-buffer".as_ptr(), libc::MFD_CLOEXEC) };
        assert!(fd >= 0, "a memory file is made for the buffer");
        let mut file = unsafe { File::from_raw_fd(fd) };
        file.set_len(size as u64).expect("the buffer has its size");
        let pixels: Vec<u8> = [0x20u8, 0x80, 0xc0, 0xff].repeat(size as usize / 4);
        file.write_all(&pixels).expect("the buffer is written");
        let pool = self.shm.create_pool(file.as_fd(), size, &qh, ());
        let buffer = pool.create_buffer(0, width, height, stride, wl_shm::Format::Argb8888, &qh, ());
        (pool, buffer)
    }
}

/// `kachel inspect --socket SOCKET METHOD ... --json`, parsed; None while the socket does not answer.
pub fn try_inspect(socket: &Path, args: &[&str]) -> Option<Json> {
    let out = Command::new(KACHEL)
        .env("VK_ICD_FILENAMES", lavapipe_icd())
        .args(["inspect", "--socket"])
        .arg(socket)
        .args(args)
        .arg("--json")
        .output()
        .expect("kachel inspect runs");
    if !out.status.success() {
        return None;
    }
    serde_json::from_slice(&out.stdout).ok()
}

/// The surfaces of the shell (`tree`): the scene of each open bar, by name (`bar-OUTPUT`); None while the socket does not
/// answer.
pub fn try_surfaces(socket: &Path) -> Option<Json> {
    try_inspect(socket, &["tree"]).map(|tree| tree["surfaces"].clone())
}

/// The surfaces of the shell, which must answer.
pub fn surfaces(socket: &Path) -> Json {
    try_surfaces(socket).expect("the inspector answers")
}

/// The first node of type `kind` in the scene `node`, depth first.
pub fn find_node<'j>(node: &'j Json, kind: &str) -> Option<&'j Json> {
    if node["type"] == kind {
        return Some(node);
    }
    node["children"].as_array()?.iter().find_map(|child| find_node(child, kind))
}

/// A PPM (P6) image: its size and its RGB bytes.
pub fn read_ppm(bytes: &[u8]) -> (usize, usize, &[u8]) {
    let mut at = 0;
    let mut fields = Vec::new();
    while fields.len() < 4 {
        while bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        let start = at;
        while !bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        fields.push(String::from_utf8_lossy(&bytes[start..at]).into_owned());
    }
    assert_eq!(fields[0], "P6", "grim wrote a PPM");
    let width = fields[1].parse().expect("a width");
    let height = fields[2].parse().expect("a height");
    (width, height, &bytes[at + 1..])
}

pub fn pixel(data: &[u8], width: usize, x: usize, y: usize) -> [u8; 3] {
    let i = (y * width + x) * 3;
    [data[i], data[i + 1], data[i + 2]]
}
