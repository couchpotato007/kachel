//! What the sway and the nested-niri tests share: the child processes, the waits, the inspector and the screenshots (ADR 0032,
//! #260). Each test binary includes `common`, and not every test uses every item.
#![allow(dead_code)]

use std::fs;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command};
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::Value as Json;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_pointer, wl_registry};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1;

use super::lavapipe_icd;

pub const KACHEL: &str = env!("CARGO_BIN_EXE_kachel");

/// `BTN_LEFT` of linux/input-event-codes.h.
pub const BTN_LEFT: u32 = 0x110;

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

/// The state of the test's Wayland client: it sends requests and handles no events.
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
        self.pointer.button(0, BTN_LEFT, wl_pointer::ButtonState::Pressed);
        self.pointer.frame();
        self.flush();
    }

    /// A release of the left button.
    pub fn release(&mut self) {
        self.pointer.button(0, BTN_LEFT, wl_pointer::ButtonState::Released);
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
