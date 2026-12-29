//! The real clipboard of `kachel/clipboard` on a nested niri (ADR 0115, #292 part B). A program that uses the package runs on
//! the nested niri; `wl-copy` and `wl-paste` are the other clients, and a test owner (a small Wayland client in this file)
//! offers selections of its own. The history is read with `clipboard.history`, and a copy is put back with `kachel call`.
//!
//! The tests force a protocol with `KACHEL_CLIPBOARD_PROTOCOL` (a test variable, as the golden cases of the nested niri need
//! one that is known): niri offers both, so most tests use `wlr`, and one uses `ext`, one `none` (the warning W0028).
//! Nothing is proven by a sleep: "not recorded" is shown by a later copy that is recorded.

use std::fs;
use std::io::Write;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

mod common;

use common::lavapipe_icd;
use common::nested::*;
use common::wayland::{try_inspect, wait_for, Process, KACHEL};
use serde_json::Value as Json;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_registry::WlRegistry, wl_seat::WlSeat};
use wayland_client::{event_created_child, Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols_wlr::data_control::v1::client::{
    zwlr_data_control_device_v1 as dev, zwlr_data_control_manager_v1 as mgr, zwlr_data_control_offer_v1 as off,
    zwlr_data_control_source_v1 as src,
};

/// The sample bar's picture: a PNG whose size the history must report.
const PICTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/bar/pill.png");

/// A program that uses the package and offers `clip put ID`, which puts the entry on the clipboard.
const APP: &str = "import \"kachel/calls\"\nimport \"kachel/clipboard\"\nimport \"kachel/shell\"\n\npub fn main()\n  calls.offer(\"clip\", \"put\", put_entry)\n  shell.window(Text { text = \"clipboard\" })\nend\n\nfn put_entry(id: int)\n  clipboard.put(id)\nend\n";

/// The same program with a larger entry limit (16 MiB), set in `main`.
const APP_LIMITS: &str = "import \"kachel/calls\"\nimport \"kachel/clipboard\"\nimport \"kachel/shell\"\n\npub fn main()\n  clipboard.set_limits({entries = 100, total = 33554432, entry = 16777216})\n  calls.offer(\"clip\", \"put\", put_entry)\n  shell.window(Text { text = \"clipboard\" })\nend\n\nfn put_entry(id: int)\n  clipboard.put(id)\nend\n";

/// A program that uses no clipboard package.
const APP_PLAIN: &str = "import \"kachel/shell\"\n\npub fn main()\n  shell.window(Text { text = \"plain\" })\nend\n";

/// A text of 9 MiB: over the default entry limit of 8 MiB.
const BIG: usize = 9 * 1024 * 1024;

/// Writes `main.kl` of a new program in `dir` and returns the directory.
fn app(dir: &Path, source: &str) -> PathBuf {
    fs::create_dir_all(dir).expect("the program directory is created");
    fs::write(dir.join("main.kl"), source).expect("the program is written");
    dir.to_path_buf()
}

/// Runs the program in `dir` on the setup with `protocol` as the clipboard's protocol. Waits until the inspector answers.
fn run_app(setup: &NestedNiri, dir: &Path, protocol: &str) -> (PathBuf, Process) {
    let socket = dir.join("inspect.sock");
    let child = setup
        .command(KACHEL)
        .arg("run")
        .arg("--inspect-socket")
        .arg(&socket)
        .arg(dir)
        .env("VK_ICD_FILENAMES", lavapipe_icd())
        .env("KACHEL_CLIPBOARD_PROTOCOL", protocol)
        .stdout(Stdio::null())
        .stderr(fs::File::create(dir.join("kachel.err")).expect("the stderr log is created"))
        .spawn()
        .expect("kachel runs");
    wait_for("the inspector to answer", || try_inspect(&socket, &["clipboard.history"]).is_some());
    (socket, Process(child))
}

/// The answer of `clipboard.history`.
fn history(socket: &Path) -> Json {
    try_inspect(socket, &["clipboard.history"]).expect("the inspector answers")
}

/// The entries of `clipboard.history`, newest first.
fn entries(socket: &Path) -> Vec<Json> {
    history(socket)["entries"].as_array().expect("the entries are a list").clone()
}

/// The text of the newest entry, if it is a text.
fn top_text(socket: &Path) -> Option<String> {
    entries(socket).first().and_then(|entry| entry["text"].as_str().map(str::to_string))
}

/// Puts the entry `id` on the clipboard through `kachel call`, with the program's `clip put`.
fn put(socket: &Path, id: u64) {
    let out = Command::new(KACHEL)
        .args(["call", "--socket"])
        .arg(socket)
        .args(["clip", "put", &id.to_string()])
        .output()
        .expect("kachel call runs");
    assert!(out.status.success(), "kachel call clip put {id}: {}", String::from_utf8_lossy(&out.stderr));
}

/// Copies `input` with `wl-copy` (extra arguments first, such as `--primary` or `-t image/png`).
fn wl_copy(setup: &NestedNiri, args: &[&str], input: &[u8]) {
    let mut child = setup
        .command("wl-copy")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("wl-copy runs");
    child.stdin.take().expect("the stdin of wl-copy").write_all(input).expect("wl-copy takes the input");
    let status = child.wait().expect("wl-copy ends");
    assert!(status.success(), "wl-copy {args:?} ends with {status}");
}

/// The clipboard as `wl-paste` gives it, with `args` (for example `-t image/png` or `-n`).
fn wl_paste(setup: &NestedNiri, args: &[&str]) -> Vec<u8> {
    let out = setup.command("wl-paste").args(args).output().expect("wl-paste runs");
    assert!(out.status.success(), "wl-paste {args:?} ends with {}", out.status);
    out.stdout
}

/// The width and the height of a PNG, from its header.
fn png_size(bytes: &[u8]) -> (u64, u64) {
    let width = u32::from_be_bytes(bytes[16..20].try_into().expect("four bytes"));
    let height = u32::from_be_bytes(bytes[20..24].try_into().expect("four bytes"));
    (u64::from(width), u64::from(height))
}

/// Whether the tools of the tests are on PATH; prints the first that is not (the test is then skipped).
fn clipboard_tools_present() -> bool {
    if !tools_present() {
        return false;
    }
    for tool in ["wl-copy", "wl-paste"] {
        if !on_path(tool) {
            eprintln!("skipped: `{tool}` is not on PATH; the clipboard tests run in the devshell");
            return false;
        }
    }
    true
}

/// The entry with the text `text`, if it is in the history.
fn entry_with_text<'j>(list: &'j [Json], text: &str) -> Option<&'j Json> {
    list.iter().find(|entry| entry["text"].as_str() == Some(text))
}

// The test owner: a small client that offers a selection of its own and counts the sends of the program.

/// What the owner does when a paste asks for its bytes.
#[derive(Clone)]
enum Behaviour {
    /// Writes the bytes and closes the pipe.
    Write(Vec<u8>),
    /// Never writes and keeps the pipe open.
    Hang,
}

/// The state of the owner's connection.
struct Owner {
    behaviour: Behaviour,
    sends: Arc<AtomicUsize>,
    held: Vec<OwnedFd>,
}

/// Offers `types` on the setup from a client of its own, with `behaviour`. The client keeps the selection until the setup
/// ends. Returns the count of the sends that the program made.
fn offer(setup: &NestedNiri, types: &[&str], behaviour: Behaviour) -> Arc<AtomicUsize> {
    let sends = Arc::new(AtomicUsize::new(0));
    let socket = setup.runtime_dir().join(setup.var("WAYLAND_DISPLAY"));
    let stream = std::os::unix::net::UnixStream::connect(&socket).expect("the owner connects to the display");
    let conn = Connection::from_socket(stream).expect("the owner has a connection");
    let (globals, mut queue) = registry_queue_init::<Owner>(&conn).expect("the globals are listed");
    let qh = queue.handle();
    let manager: mgr::ZwlrDataControlManagerV1 = globals.bind(&qh, 1..=2, ()).expect("the manager is bound");
    let seat: WlSeat = globals.bind(&qh, 1..=9, ()).expect("the seat is bound");
    let device = manager.get_data_device(&seat, &qh, ());
    let source = manager.create_data_source(&qh, ());
    for mime in types {
        source.offer(mime.to_string());
    }
    device.set_selection(Some(&source));
    let mut owner = Owner { behaviour, sends: Arc::clone(&sends), held: Vec::new() };
    queue.roundtrip(&mut owner).expect("the owner's selection is sent");
    std::thread::spawn(move || {
        // The thread ends with the connection, which the setup closes when it ends.
        let _keep = (conn, source, device, manager);
        while queue.blocking_dispatch(&mut owner).is_ok() {}
    });
    sends
}

impl Dispatch<WlRegistry, GlobalListContents> for Owner {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSeat, ()> for Owner {
    fn event(_: &mut Self, _: &WlSeat, _: <WlSeat as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<mgr::ZwlrDataControlManagerV1, ()> for Owner {
    fn event(
        _: &mut Self,
        _: &mgr::ZwlrDataControlManagerV1,
        _: mgr::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<dev::ZwlrDataControlDeviceV1, ()> for Owner {
    fn event(
        _: &mut Self,
        _: &dev::ZwlrDataControlDeviceV1,
        _: dev::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }

    event_created_child!(Owner, dev::ZwlrDataControlDeviceV1, [
        dev::EVT_DATA_OFFER_OPCODE => (off::ZwlrDataControlOfferV1, ()),
    ]);
}

impl Dispatch<off::ZwlrDataControlOfferV1, ()> for Owner {
    fn event(
        _: &mut Self,
        _: &off::ZwlrDataControlOfferV1,
        _: off::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<src::ZwlrDataControlSourceV1, ()> for Owner {
    fn event(
        owner: &mut Self,
        _: &src::ZwlrDataControlSourceV1,
        event: src::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            src::Event::Send { fd, .. } => {
                owner.sends.fetch_add(1, Ordering::SeqCst);
                match owner.behaviour.clone() {
                    Behaviour::Write(bytes) => {
                        let _ = fs::File::from(fd).write_all(&bytes);
                    }
                    Behaviour::Hang => owner.held.push(fd),
                }
            }
            _ => {}
        }
    }
}

// The tests: each starts its own setup, so they run one at a time.

#[test]
fn copies_are_recorded_with_their_text_and_their_picture_size_and_a_repeat_moves_up() {
    if !clipboard_tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = test_dir("clip_copies");
    let setup = NestedNiri::start(&dir);
    let program = app(&dir.join("app"), APP);
    let (socket, _run) = run_app(&setup, &program, "wlr");

    wl_copy(&setup, &[], b"hello");
    wait_for("the text to be recorded", || top_text(&socket).as_deref() == Some("hello"));
    let first = entry_with_text(&entries(&socket), "hello").expect("the text is there")["id"].clone();

    let picture = fs::read(PICTURE).expect("the sample picture is read");
    wl_copy(&setup, &["-t", "image/png"], &picture);
    let (width, height) = png_size(&picture);
    wait_for("the picture to be recorded with its size", || {
        entries(&socket)
            .first()
            .is_some_and(|entry| entry["kind"] == "picture" && entry["width"] == width && entry["height"] == height)
    });

    // The same text again goes to the top, with the id it had.
    wl_copy(&setup, &[], b"hello");
    wait_for("the repeated text to move to the top", || top_text(&socket).as_deref() == Some("hello"));
    let list = entries(&socket);
    assert_eq!(list.len(), 2, "the repeat is no second entry: {list:?}");
    assert_eq!(list[0]["id"], first, "the entry keeps its id");
    assert_eq!(list[0]["size"], 5);
}

#[test]
fn the_primary_selection_is_not_recorded_and_a_later_copy_is() {
    if !clipboard_tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = test_dir("clip_primary");
    let setup = NestedNiri::start(&dir);
    let program = app(&dir.join("app"), APP);
    let (socket, _run) = run_app(&setup, &program, "ext");

    wl_copy(&setup, &["--primary"], b"primary text");
    wl_copy(&setup, &[], b"after");
    wait_for("the later copy to be recorded", || top_text(&socket).as_deref() == Some("after"));
    assert!(entry_with_text(&entries(&socket), "primary text").is_none(), "the primary selection is not recorded");
}

#[test]
fn put_puts_the_whole_text_and_the_picture_back_and_adds_no_entry() {
    if !clipboard_tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = test_dir("clip_put");
    let setup = NestedNiri::start(&dir);
    let program = app(&dir.join("app"), APP);
    let (socket, _run) = run_app(&setup, &program, "ext");

    // A text over 1000 characters: the history holds its first 1000, and `put` gives the whole of it back.
    let long: String = (0..1500).map(|i| char::from(b'a' + (i % 26) as u8)).collect();
    wl_copy(&setup, &[], long.as_bytes());
    wait_for("the long text to be recorded", || entries(&socket).first().is_some_and(|entry| entry["size"] == 1500));
    let id = entries(&socket)[0]["id"].as_u64().expect("the id is a number");
    let before = entries(&socket).len();
    put(&socket, id);
    wait_for("the long text to be on the clipboard", || wl_paste(&setup, &["-n"]) == long.as_bytes());
    assert_eq!(entries(&socket).len(), before, "the put of our own copy adds no entry");

    let picture = fs::read(PICTURE).expect("the sample picture is read");
    wl_copy(&setup, &["-t", "image/png"], &picture);
    wait_for("the picture to be recorded", || entries(&socket).first().is_some_and(|e| e["kind"] == "picture"));
    let picture_id = entries(&socket)[0]["id"].as_u64().expect("the id is a number");
    put(&socket, picture_id);
    wait_for("the picture to be on the clipboard", || wl_paste(&setup, &["-t", "image/png"]) == picture);
    assert_eq!(entries(&socket).len(), before + 1, "the put of the picture adds no entry either");
}

#[test]
fn the_history_survives_a_hot_reload() {
    if !clipboard_tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = test_dir("clip_reload");
    let setup = NestedNiri::start(&dir);
    let program = app(&dir.join("app"), APP);
    let (socket, _run) = run_app(&setup, &program, "ext");

    wl_copy(&setup, &[], b"kept");
    wait_for("the text to be recorded", || top_text(&socket).as_deref() == Some("kept"));
    let id = entries(&socket)[0]["id"].clone();
    put(&socket, id.as_u64().expect("the id is a number"));

    // A change of the program is a hot reload: the history and the thread go on, and so does the put.
    fs::write(program.join("main.kl"), format!("{APP}\n-- reloaded\n")).expect("the program is changed");
    wait_for("the reload", || try_inspect(&socket, &["reload.status"]).is_some_and(|status| status["generation"] == 2));
    assert_eq!(entries(&socket)[0]["id"], id, "the entry keeps its id across the reload");
    assert_eq!(wl_paste(&setup, &["-n"]), b"kept", "what the shell put on the clipboard is still there");
    wl_copy(&setup, &[], b"new");
    wait_for("a copy after the reload to be recorded", || top_text(&socket).as_deref() == Some("new"));
    put(&socket, id.as_u64().expect("the id is a number"));
    wait_for("the text to be on the clipboard after the reload", || wl_paste(&setup, &["-n"]) == b"kept");
}

#[test]
fn a_copy_over_the_limit_is_not_recorded_and_the_next_one_is() {
    if !clipboard_tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = test_dir("clip_limit");
    let setup = NestedNiri::start(&dir);
    let program = app(&dir.join("app"), APP);
    let (socket, _run) = run_app(&setup, &program, "wlr");

    wl_copy(&setup, &[], &vec![b'x'; BIG]);
    wl_copy(&setup, &[], b"small");
    wait_for("the small copy to be recorded", || top_text(&socket).as_deref() == Some("small"));
    let list = entries(&socket);
    assert_eq!(list.len(), 1, "the copy over 8 MiB is not recorded: {list:?}");
}

#[test]
fn set_limits_lets_a_larger_text_through() {
    if !clipboard_tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = test_dir("clip_setlimits");
    let setup = NestedNiri::start(&dir);
    let program = app(&dir.join("app"), APP_LIMITS);
    let (socket, _run) = run_app(&setup, &program, "wlr");

    wl_copy(&setup, &[], &vec![b'y'; BIG]);
    wait_for("the text of 9 MiB to be recorded", || {
        entries(&socket).first().is_some_and(|entry| entry["size"] == BIG as u64)
    });
}

#[test]
fn a_program_without_the_package_leaves_the_owner_without_a_send() {
    if !clipboard_tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = test_dir("clip_plain");
    let setup = NestedNiri::start(&dir);
    let program = app(&dir.join("app"), APP_PLAIN);
    let (_socket, _run) = run_app(&setup, &program, "wlr");

    let sends = offer(&setup, &["text/plain;charset=utf-8"], Behaviour::Write(b"unread".to_vec()));
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(sends.load(Ordering::SeqCst), 0, "nothing reads a clipboard that no program records");
}

#[test]
fn a_secret_is_never_read_and_the_next_copy_is_recorded() {
    if !clipboard_tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = test_dir("clip_secret");
    let setup = NestedNiri::start(&dir);
    let program = app(&dir.join("app"), APP);
    let (socket, _run) = run_app(&setup, &program, "ext");

    let sends = offer(&setup, &["text/plain", "x-kde-passwordManagerHint"], Behaviour::Write(b"hunter2".to_vec()));
    wl_copy(&setup, &[], b"after");
    wait_for("the copy after the secret to be recorded", || top_text(&socket).as_deref() == Some("after"));
    assert_eq!(sends.load(Ordering::SeqCst), 0, "a secret is never read");
    assert!(entry_with_text(&entries(&socket), "hunter2").is_none());
}

#[test]
fn an_owner_that_never_writes_is_given_up_and_the_next_copy_is_recorded_at_once() {
    if !clipboard_tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = test_dir("clip_hang");
    let setup = NestedNiri::start(&dir);
    let program = app(&dir.join("app"), APP);
    let (socket, _run) = run_app(&setup, &program, "wlr");

    let sends = offer(&setup, &["text/plain"], Behaviour::Hang);
    wait_for("the program to ask the owner for its text", || sends.load(Ordering::SeqCst) == 1);
    wl_copy(&setup, &[], b"later");
    wait_for("the later copy to be recorded", || top_text(&socket).as_deref() == Some("later"));
    assert_eq!(sends.load(Ordering::SeqCst), 1, "the program asked once");
}

#[test]
fn the_ext_protocol_records_a_copy_when_forced() {
    if !clipboard_tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = test_dir("clip_ext");
    let setup = NestedNiri::start(&dir);
    let program = app(&dir.join("app"), APP);
    let (socket, _run) = run_app(&setup, &program, "ext");

    wl_copy(&setup, &[], b"ext copy");
    wait_for("the copy to be recorded through ext-data-control-v1", || {
        top_text(&socket).as_deref() == Some("ext copy")
    });
}

#[test]
fn without_a_protocol_the_run_warns_once_and_records_nothing() {
    if !clipboard_tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = test_dir("clip_none");
    let setup = NestedNiri::start(&dir);
    let program = app(&dir.join("app"), APP);
    let (socket, _run) = run_app(&setup, &program, "none");

    wl_copy(&setup, &[], b"unseen");
    let log = dir.join("app").join("kachel.err");
    wait_for("the warning", || fs::read_to_string(&log).unwrap_or_default().contains("W0028"));
    let answer = history(&socket);
    assert_eq!(answer["recording"], Json::Bool(false), "no protocol, no recording: {answer}");
    assert!(entries(&socket).is_empty());
    let stderr = fs::read_to_string(dir.join("app").join("kachel.err")).unwrap_or_default();
    assert_eq!(stderr.matches("warning[W0028]").count(), 1, "one warning that nothing can be recorded: {stderr}");
}

#[test]
fn a_copy_of_the_shell_itself_is_not_recorded_twice() {
    if !clipboard_tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = test_dir("clip_own");
    let setup = NestedNiri::start(&dir);
    let program = app(&dir.join("app"), APP);
    let (socket, _run) = run_app(&setup, &program, "ext");

    wl_copy(&setup, &[], b"once");
    wait_for("the text to be recorded", || top_text(&socket).as_deref() == Some("once"));
    let id = entries(&socket)[0]["id"].as_u64().expect("the id is a number");
    put(&socket, id);
    wait_for("the put to be on the clipboard", || wl_paste(&setup, &["-n"]) == b"once");
    wl_copy(&setup, &[], b"other");
    wait_for("a later copy to be recorded", || top_text(&socket).as_deref() == Some("other"));
    assert_eq!(entries(&socket).len(), 2, "the shell's own copy is not recorded a second time");
}
