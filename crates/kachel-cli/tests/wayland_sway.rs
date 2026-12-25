//! The Wayland backend against headless sway (ADR 0032, M2 #30). `sway` and `grim` must be on PATH, as in the devshell; without
//! them the test prints why it does nothing. The test starts sway with `WLR_BACKENDS=headless WLR_RENDERER=pixman`, runs a shell
//! on its display, and checks that the bar is on the output (grim), that the pointer hovers and presses the bar's button and
//! that a click reaches it, and that a created output gets a bar that closes when the output is unplugged. Every wait has a timeout, and every process is killed on
//! the way out, also when the test fails.

use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

mod common;

use common::{flag, BACKENDS};
use serde_json::Value as Json;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_pointer, wl_registry};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1;

const KACHEL: &str = env!("CARGO_BIN_EXE_kachel");

/// `BTN_LEFT` of linux/input-event-codes.h.
const BTN_LEFT: u32 = 0x110;

/// The size of the first output (`SWAY_CONFIG`).
const OUTPUT_SIZE: (u32, u32) = (800, 600);

/// The longest a single wait may take.
const TIMEOUT: Duration = Duration::from_secs(20);

/// A bar with a text and a button; the text shows the clicks of the button (its state, ADR 0024).
const SHELL: &str = "import \"kachel/shell\"

-- One bar per output: its name and the clicks of its button.
component Bar({output})
  state clicks = 0
  state hot = false
  -- The last phase of a drag on the text `drag`, with its way in y (ADR 0096).
  state drag = \"\"
  Row { paint = [Fill(#000000)], gap = 6px,
    Text { text = \"{output} {clicks}\", size = 16px },
    Text {
      text = \"+\",
      on_click = fn()
        clicks = clicks + 1
      end,
      on_hover = fn(h) hot = h end,
      padding = 4px, radius = 4px, color = #ffffff, paint = [Fill(#333333)],
      hover = { paint = [Fill(#4c566a)] }, pressed = { paint = [Fill(#64748b)] },
    },
    Text {
      text = \"drag\",
      on_drag = fn(d) drag = \"{d.phase} {d.dy}\" end,
      padding = 4px, paint = [Fill(#333333)],
    },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
";

/// The sway configuration: the first output is 800 by 600 at the origin, and the desktop is a flat colour (so that the bar is
/// told apart from it on a screenshot). An output that is added later gets no colour: swaybg draws it on the layer Background,
/// where the surface that comes last is on top, so it could cover a background of the shell.
const SWAY_CONFIG: &str = "output HEADLESS-1 mode 800x600 pos 0 0
output HEADLESS-1 bg #336699 solid_color
";

/// The colour of the desktop of `SWAY_CONFIG`.
const DESKTOP: [u8; 3] = [0x33, 0x66, 0x99];

/// A child process that is killed when it is dropped, so that a failing test leaves nothing running.
struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A headless sway on its own runtime directory, with its display and its IPC socket.
struct Sway {
    _process: Process,
    dir: PathBuf,
    display: String,
    ipc: PathBuf,
}

impl Sway {
    fn start(dir: &Path) -> Sway {
        Sway::start_with(dir, "")
    }

    /// Starts sway with `SWAY_CONFIG` and the lines `extra` after it.
    fn start_with(dir: &Path, extra: &str) -> Sway {
        let _ = fs::remove_dir_all(dir);
        fs::create_dir_all(dir).expect("the runtime directory is created");
        // sway refuses a runtime directory that other users can reach.
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).expect("the runtime directory is private");
        let config = dir.join("sway.conf");
        fs::write(&config, format!("{SWAY_CONFIG}{extra}")).expect("the sway configuration is written");
        let log = fs::File::create(dir.join("sway.log")).expect("the sway log is created");
        let child = Command::new("sway")
            .arg("-c")
            .arg(&config)
            .env("XDG_RUNTIME_DIR", dir)
            .env("WLR_BACKENDS", "headless")
            .env("WLR_RENDERER", "pixman")
            .env("WLR_LIBINPUT_NO_DEVICES", "1")
            .env("LIBSEAT_BACKEND", "noop")
            .stdin(Stdio::null())
            .stdout(log.try_clone().expect("the log can be shared"))
            .stderr(log)
            .spawn()
            .expect("sway starts");
        let mut sway =
            Sway { _process: Process(child), dir: dir.to_path_buf(), display: String::new(), ipc: PathBuf::new() };
        wait_for("the sway display", || {
            let display = names_in(dir, "wayland-").into_iter().find(|name| !name.ends_with(".lock"));
            let ipc = names_in(dir, "sway-ipc.").into_iter().find(|name| name.ends_with(".sock"));
            match (display, ipc) {
                (Some(display), Some(ipc)) => {
                    sway.display = display;
                    sway.ipc = dir.join(ipc);
                    true
                }
                _ => false,
            }
        });
        sway
    }

    /// Runs `swaymsg` with the arguments, within ten seconds; its output is returned.
    fn msg(&self, args: &[&str]) -> String {
        let out = Command::new("timeout")
            .arg("10")
            .arg("swaymsg")
            .args(args)
            .env("SWAYSOCK", &self.ipc)
            .env("XDG_RUNTIME_DIR", &self.dir)
            .output()
            .expect("swaymsg runs");
        assert!(out.status.success(), "swaymsg {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// The screenshot of the output `name` in `format` (`ppm` or `png`), within ten seconds.
    fn grim(&self, name: &str, format: &str, file: &Path) {
        let status = Command::new("timeout")
            .arg("10")
            .arg("grim")
            .args(["-o", name, "-t", format])
            .arg(file)
            .env("XDG_RUNTIME_DIR", &self.dir)
            .env("WAYLAND_DISPLAY", &self.display)
            .status()
            .expect("grim runs");
        assert!(status.success(), "grim of {name} failed");
    }
}

/// The names in `dir` that start with `prefix`.
fn names_in(dir: &Path, prefix: &str) -> Vec<String> {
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
fn wait_for(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !check() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        sleep(Duration::from_millis(100));
    }
}

/// The state of the test's Wayland client: it sends requests and handles no events.
struct Nothing;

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
struct VirtualPointer {
    conn: Connection,
    queue: EventQueue<Nothing>,
    state: Nothing,
    pointer: ZwlrVirtualPointerV1,
}

impl VirtualPointer {
    fn connect(dir: &Path, display: &str) -> VirtualPointer {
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

    fn flush(&mut self) {
        self.conn.flush().expect("the requests are sent");
        self.queue.roundtrip(&mut self.state).expect("the roundtrip completes");
    }

    /// Moves the pointer to (x, y) of the output of `size`.
    fn move_to(&mut self, x: u32, y: u32, size: (u32, u32)) {
        self.pointer.motion_absolute(0, x, y, size.0, size.1);
        self.pointer.frame();
        self.flush();
    }

    /// A press of the left button.
    fn press(&mut self) {
        self.pointer.button(0, BTN_LEFT, wl_pointer::ButtonState::Pressed);
        self.pointer.frame();
        self.flush();
    }

    /// A release of the left button.
    fn release(&mut self) {
        self.pointer.button(0, BTN_LEFT, wl_pointer::ButtonState::Released);
        self.pointer.frame();
        self.flush();
    }

    /// A vertical scroll of `dy` logical pixels, positive towards the end, from a finger, which moves the pixels given.
    fn scroll_y(&mut self, dy: f64) {
        self.pointer.axis_source(wl_pointer::AxisSource::Finger);
        self.pointer.axis(0, wl_pointer::Axis::VerticalScroll, dy);
        self.pointer.frame();
        self.flush();
    }
}

/// Whether `name` is an executable on PATH.
fn on_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(name).is_file()))
}

/// `kachel inspect --socket SOCKET METHOD ... --json`, parsed; None while the socket does not answer.
fn try_inspect(socket: &Path, args: &[&str]) -> Option<Json> {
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
fn try_surfaces(socket: &Path) -> Option<Json> {
    try_inspect(socket, &["tree"]).map(|tree| tree["surfaces"].clone())
}

/// The surfaces of the shell, which must answer.
fn surfaces(socket: &Path) -> Json {
    try_surfaces(socket).expect("the inspector answers")
}

/// The first node of type `kind` in the scene `node`, depth first.
fn find_node<'j>(node: &'j Json, kind: &str) -> Option<&'j Json> {
    if node["type"] == kind {
        return Some(node);
    }
    node["children"].as_array()?.iter().find_map(|child| find_node(child, kind))
}

/// Whether `node` is a button of the test shells: an element with a click handler or a `hover` block.
fn is_button(node: &Json) -> bool {
    !node["props"]["on_click"].is_null() || !node["modifiers"].is_null()
}

/// The first button in the scene `node`, depth first.
fn find_button(node: &Json) -> Option<&Json> {
    let mut found = Vec::new();
    buttons(node, &mut found);
    found.first().copied()
}

/// The text of the bar `bar-OUTPUT`, if it is open and drawn.
fn bar_text(surfaces: &Json, bar: &str) -> Option<String> {
    let root = &surfaces[bar]["root"];
    let text = find_node(root, "Text")?;
    text["props"]["text"].as_str().map(str::to_string)
}

/// The `hovered` and `pressed` flags of the button of `bar-HEADLESS-1`, as the inspector shows them; None while not drawn.
/// The `hot` state of the test bar, which its button's `on_hover` sets (#117), or None while the inspector cannot answer.
fn hot_state(socket: &Path) -> Option<bool> {
    try_inspect(socket, &["state.get", "path=Bar"])?["state"]["hot"].as_bool()
}

fn button_state(socket: &Path) -> Option<(bool, bool)> {
    let surfaces = try_surfaces(socket)?;
    let button = find_button(&surfaces["bar-HEADLESS-1"]["root"])?;
    Some((button["hovered"].as_bool()?, button["pressed"].as_bool()?))
}

/// The frames the bar `bar` has drawn, from its scene (`frames`).
fn bar_frames(surfaces: &Json, bar: &str) -> Option<u64> {
    surfaces[bar]["frames"].as_u64()
}

/// A PPM (P6) image: its size and its RGB bytes.
fn read_ppm(bytes: &[u8]) -> (usize, usize, &[u8]) {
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

fn pixel(data: &[u8], width: usize, x: usize, y: usize) -> [u8; 3] {
    let i = (y * width + x) * 3;
    [data[i], data[i + 1], data[i + 2]]
}

#[test]
fn bars_show_on_each_output_take_clicks_and_close_with_their_output() {
    for tool in ["sway", "grim", "timeout"] {
        if !on_path(tool) {
            eprintln!("skipped: `{tool}` is not on PATH; the Wayland test runs in the devshell (`nix develop`)");
            return;
        }
    }
    for backend in BACKENDS {
        bars_on_each_output(backend);
    }
}

/// `shell.each_output` with a background (`BACKGROUND_SHELL`): an output added while the shell runs gets its background
/// and its bar, and unplugging it closes both and leaves HEADLESS-1 alone (ADR 0091, story 13).
#[test]
fn a_background_follows_its_output_on_sway() {
    for tool in ["sway", "grim", "timeout"] {
        if !on_path(tool) {
            eprintln!("skipped: `{tool}` is not on PATH; the Wayland test runs in the devshell (`nix develop`)");
            return;
        }
    }
    for backend in BACKENDS {
        background_follows_output_on(backend);
    }
}

fn background_follows_output_on(backend: &str) {
    let base = std::env::temp_dir().join(format!("kachel-sway-{}-f{backend}", std::process::id()));
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("wayland-sway");
    fs::create_dir_all(&out).expect("the output directory is created");
    let sway = Sway::start(&base.join("run"));
    let shell = base.join("main.kl");
    fs::write(&shell, BACKGROUND_SHELL).expect("the shell is written");
    let (socket, kachel) = run_shell(&sway, &base, backend, &shell);
    wait_for("the background of HEADLESS-1 to be open", || {
        try_surfaces(&socket).is_some_and(|s| s.get("background-HEADLESS-1").is_some())
    });

    // An output added while the shell runs: it gets a background and a bar of its own.
    sway.msg(&["create_output"]);
    wait_for("the background of HEADLESS-2 to open", || {
        try_surfaces(&socket).is_some_and(|s| s.get("background-HEADLESS-2").is_some())
    });
    wait_for("the bar of HEADLESS-2 to open", || {
        try_surfaces(&socket).and_then(|s| bar_text(&s, "bar-HEADLESS-2")).is_some()
    });
    assert_eq!(surfaces(&socket)["background-HEADLESS-2"]["kind"], "background", "the new surface is a background");
    // The blue of the background shows below the bar of HEADLESS-2, and the bar stays translucent over it.
    let shot = base.join("second.ppm");
    wait_for("the background to be on the screenshot of HEADLESS-2", || {
        sway.grim("HEADLESS-2", "ppm", &shot);
        let bytes = fs::read(&shot).expect("the screenshot is read");
        let (width, height, data) = read_ppm(&bytes);
        pixel(data, width, 2, height / 2) == [0x00, 0x00, 0xff]
    });
    sway.grim("HEADLESS-2", "png", &out.join(format!("background-HEADLESS-2-{backend}.png")));

    // Unplugged, its background and its bar close; HEADLESS-1 keeps its background.
    sway.msg(&["output", "HEADLESS-2", "unplug"]);
    wait_for("the background of HEADLESS-2 to close", || {
        try_surfaces(&socket).is_some_and(|s| s.get("background-HEADLESS-2").is_none())
    });
    wait_for("the bar of HEADLESS-2 to close", || {
        try_surfaces(&socket).is_some_and(|s| s.get("bar-HEADLESS-2").is_none())
    });
    assert!(surfaces(&socket).get("background-HEADLESS-1").is_some(), "the background of HEADLESS-1 stays open");

    drop(kachel);
    drop(sway);
    let _ = fs::remove_dir_all(&base);
}

/// The lavapipe ICD file of the devshell, for the `kachel` processes of the scenario (ADR 0037).
fn lavapipe_icd() -> String {
    std::env::var("KACHEL_LAVAPIPE_ICD").expect("the devshell sets KACHEL_LAVAPIPE_ICD for the sway scenario")
}

/// Runs `shell` with `kachel run` on the display of `sway`, its inspector socket in `base`, and waits until its first bar
/// (HEADLESS-1) is drawn. The process is killed when the returned guard is dropped; the socket is returned with it.
fn run_shell(sway: &Sway, base: &Path, backend: &str, shell: &Path) -> (PathBuf, Process) {
    run_shell_to(sway, base, backend, shell, Stdio::null())
}

/// As `run_shell`, with what the program prints going to `stdout`. The frame log is `base`/frames.jsonl.
fn run_shell_to(sway: &Sway, base: &Path, backend: &str, shell: &Path, stdout: Stdio) -> (PathBuf, Process) {
    // The shell runs on the display; the inspector socket opens with its first bar.
    let socket = base.join("inspect.sock");
    let kachel = spawn_kachel(sway, base, backend, shell, stdout);
    wait_for("the bar of HEADLESS-1 to be drawn", || {
        try_surfaces(&socket).is_some_and(|s| s.get("bar-HEADLESS-1").is_some_and(|bar| bar.get("root").is_some()))
    });
    (socket, kachel)
}

/// `kachel run` of `shell` on the display of `sway`, without waiting for anything: its inspector socket is `base`/inspect.sock,
/// its stderr goes to `base`/kachel.err. The process is killed when the returned guard is dropped.
fn spawn_kachel(sway: &Sway, base: &Path, backend: &str, shell: &Path, stdout: Stdio) -> Process {
    spawn_kachel_in(sway, base, backend, shell, stdout, None)
}

/// As `spawn_kachel`, with the locale `LC_ALL` of the process when `locale` is given: the compose table of a dead key
/// depends on it (ADR 0101, point 11).
fn spawn_kachel_in(
    sway: &Sway,
    base: &Path,
    backend: &str,
    shell: &Path,
    stdout: Stdio,
    locale: Option<&str>,
) -> Process {
    let mut command = Command::new(KACHEL);
    command
        .arg("run")
        .arg(flag(backend))
        .arg("--inspect-socket")
        .arg(base.join("inspect.sock"))
        .arg(shell)
        .env("XDG_RUNTIME_DIR", &sway.dir)
        .env("WAYLAND_DISPLAY", &sway.display)
        .env_remove("NIRI_SOCKET")
        .env("KACHEL_FRAME_LOG", base.join("frames.jsonl"))
        .env("VK_ICD_FILENAMES", lavapipe_icd());
    if let Some(locale) = locale {
        command.env("LC_ALL", locale);
    }
    Process(
        command
            .stdout(stdout)
            .stderr(fs::File::create(base.join("kachel.err")).expect("the stderr log is created"))
            .spawn()
            .expect("kachel runs"),
    )
}

/// A bar whose button fades to its hover colour in 300 ms (`transition_colors`, ADR 0067).
const FADE_SHELL: &str = "import \"kachel/shell\"

component Bar({output})
  Row { gap = 6px,
    Text { text = \"{output}\", size = 16px },
    Text {
      text = \"+\",
      padding = 4px, radius = 4px, color = #ffffff, paint = [Fill(#333333)] ~ Ease(300ms),
      hover = { paint = [Fill(#4c566a)] },
    },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
";

#[test]
fn a_hover_transition_draws_frames_until_it_settles_on_sway() {
    for tool in ["sway", "grim", "timeout"] {
        if !on_path(tool) {
            eprintln!("skipped: `{tool}` is not on PATH; the Wayland test runs in the devshell (`nix develop`)");
            return;
        }
    }
    for backend in BACKENDS {
        hover_transition_on(backend);
    }
}

/// A hover that starts a 300 ms fade draws frames while it runs, one per frame callback of the surface (ADR 0032), and none
/// once it has settled: the frame count rises by more than 3 within 2 s, and does not move over the second after that.
fn hover_transition_on(backend: &str) {
    let base = std::env::temp_dir().join(format!("kachel-sway-fade-{}-{backend}", std::process::id()));
    let sway = Sway::start(&base.join("run"));
    let shell = base.join("main.kl");
    fs::write(&shell, FADE_SHELL).expect("the shell is written");
    let (socket, kachel) = run_shell(&sway, &base, backend, &shell);

    let tree = surfaces(&socket);
    let button = find_button(&tree["bar-HEADLESS-1"]["root"]).expect("the bar has a button");
    let (x, y) = (
        button["bounds"]["x"].as_f64().expect("x") + button["bounds"]["w"].as_f64().expect("w") / 2.0,
        button["bounds"]["y"].as_f64().expect("y") + button["bounds"]["h"].as_f64().expect("h") / 2.0,
    );
    let mut pointer = VirtualPointer::connect(&sway.dir, &sway.display);
    pointer.move_to(x as u32, y as u32, OUTPUT_SIZE);
    wait_for("the button to be hovered", || button_state(&socket) == Some((true, false)));
    let before = bar_frames(&surfaces(&socket), "bar-HEADLESS-1").expect("the bar has a frame count");

    let deadline = Instant::now() + Duration::from_secs(2);
    while bar_frames(&surfaces(&socket), "bar-HEADLESS-1").expect("the frame count") <= before + 3 {
        assert!(Instant::now() < deadline, "the fade draws more than 3 frames within 2 s of the hover (from {before})");
        sleep(Duration::from_millis(50));
    }
    // Settled: one second for the 300 ms fade to end, then one more second with no frame.
    sleep(Duration::from_secs(1));
    let settled = bar_frames(&surfaces(&socket), "bar-HEADLESS-1");
    sleep(Duration::from_secs(1));
    let after = bar_frames(&surfaces(&socket), "bar-HEADLESS-1");
    eprintln!("{backend}: the fade drew frames {before} -> {settled:?}, then {after:?} one second later");
    assert_eq!(after, settled, "no frame once the fade has settled");

    drop(kachel);
    drop(sway);
    let _ = fs::remove_dir_all(&base);
}

/// The scenario of the test on `backend` (ADR 0049): its own sway, and its own shell on that sway's display. The bars are
/// drawn on the GPU presenting on the Wayland surface (ADR 0063), on lavapipe (`KACHEL_LAVAPIPE_ICD`, the devshell).
fn bars_on_each_output(backend: &str) {
    let base = std::env::temp_dir().join(format!("kachel-sway-{}-{backend}", std::process::id()));
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("wayland-sway");
    fs::create_dir_all(&out).expect("the output directory is created");
    let sway = Sway::start(&base.join("run"));
    let shell = base.join("main.kl");
    fs::write(&shell, SHELL).expect("the shell is written");
    let (socket, kachel) = run_shell(&sway, &base, backend, &shell);

    // The bar is at the top of the output, and the desktop shows below it (grim, ADR 0032).
    let shot = base.join("shot.ppm");
    wait_for("the bar to be on the screenshot", || {
        sway.grim("HEADLESS-1", "ppm", &shot);
        let bytes = fs::read(&shot).expect("the screenshot is read");
        let (width, _, data) = read_ppm(&bytes);
        pixel(data, width, 2, 2) == [0, 0, 0]
    });
    let bytes = fs::read(&shot).expect("the screenshot is read");
    let (width, height, data) = read_ppm(&bytes);
    assert_eq!((width, height), (800, 600), "the output is 800 by 600");
    assert_eq!(pixel(data, width, 2, 300), DESKTOP, "the desktop shows below the bar");
    let png = out.join(format!("bar-HEADLESS-1-{backend}.png"));
    sway.grim("HEADLESS-1", "png", &png);
    eprintln!("{backend}: the bar is on the output; its screenshot is {}", png.display());

    // An idle bar draws no frame (ADR 0063): its frame count does not move over a second without a change.
    let idle = bar_frames(&surfaces(&socket), "bar-HEADLESS-1");
    sleep(Duration::from_secs(1));
    assert_eq!(bar_frames(&surfaces(&socket), "bar-HEADLESS-1"), idle, "the idle bar draws no frame");

    // A pointer click on the button reaches the bar's `on_click` (ADR 0032).
    let tree = surfaces(&socket);
    let button = find_button(&tree["bar-HEADLESS-1"]["root"]).expect("the bar has a button");
    let (x, y) = (
        button["bounds"]["x"].as_f64().expect("x") + button["bounds"]["w"].as_f64().expect("w") / 2.0,
        button["bounds"]["y"].as_f64().expect("y") + button["bounds"]["h"].as_f64().expect("h") / 2.0,
    );
    let mut pointer = VirtualPointer::connect(&sway.dir, &sway.display);
    pointer.move_to(x as u32, y as u32, OUTPUT_SIZE);
    // The pointer enters the bar before the button is pressed: the press needs the enter to be handled first.
    sleep(Duration::from_millis(300));
    // Over the button it is hovered (ADR 0033), not pressed.
    wait_for("the button to be hovered", || button_state(&socket) == Some((true, false)));
    // The enter reached the button's on_hover (#117): the bar's state says so.
    wait_for("the on_hover of the button to be called with true", || hot_state(&socket) == Some(true));
    // A press presses it; its release unpresses it and runs its on_click, which the bar shows (ADR 0032).
    pointer.press();
    wait_for("the button to be pressed", || button_state(&socket) == Some((true, true)));
    pointer.release();
    wait_for("the click to count", || {
        try_surfaces(&socket).and_then(|s| bar_text(&s, "bar-HEADLESS-1")).as_deref() == Some("HEADLESS-1 1")
    });
    assert_eq!(
        button_state(&socket),
        Some((true, false)),
        "the release unpresses the button; the pointer is still over it"
    );
    // Off the bar is a leave: nothing is hovered or pressed any more.
    pointer.move_to(400, 300, OUTPUT_SIZE);
    wait_for("the button to be left", || button_state(&socket) == Some((false, false)));
    wait_for("the on_hover of the button to be called with false", || hot_state(&socket) == Some(false));
    assert_eq!(surfaces(&socket)["bar-HEADLESS-1"]["root"]["hovered"], false, "the bar itself is not hovered either");

    // A drag on the text `drag` (ADR 0096): a press on it, a move out of the bar to the middle of the output, and a
    // release. The release ends the drag, and its way is the way from the press: the bar is at the top, so it is in y.
    let tree = surfaces(&socket);
    let (press_x, press_y) =
        drag_text_centre(&tree["bar-HEADLESS-1"]["root"], "drag").expect("the bar has the text of the drag");
    pointer.move_to(press_x, press_y, OUTPUT_SIZE);
    sleep(Duration::from_millis(300));
    pointer.press();
    pointer.move_to(400, 300, OUTPUT_SIZE);
    pointer.release();
    wait_for("the drag to end", || bar_state(&socket, "drag").is_some_and(|state| state.starts_with("DragEnd")));
    let state = bar_state(&socket, "drag").expect("the state of the bar");
    assert!(state.contains(&(300 - press_y).to_string()), "the way of the drag end is in y from the press: {state}");

    // A created output gets a bar; unplugging it closes the bar and leaves the other one (SPEC 10.6).
    sway.msg(&["create_output"]);
    wait_for("the bar of HEADLESS-2 to open", || {
        try_surfaces(&socket).and_then(|s| bar_text(&s, "bar-HEADLESS-2")).is_some()
    });
    sway.msg(&["output", "HEADLESS-2", "unplug"]);
    wait_for("the bar of HEADLESS-2 to close", || {
        try_surfaces(&socket).is_some_and(|s| s.get("bar-HEADLESS-2").is_none())
    });
    assert!(surfaces(&socket).get("bar-HEADLESS-1").is_some(), "the bar of HEADLESS-1 stays open");

    drop(kachel);
    drop(sway);
    let _ = fs::remove_dir_all(&base);
}

/// A bar with a button that toggles a panel (ADR 0073): the panel is a solid magenta box at the top right, 8 px in. A
/// second button changes the panel's margin to 20 px and back, with the size kept (#182).
const PANEL_SHELL: &str = "import \"kachel/shell\"

-- One bar per output: its name, and a button that toggles the panel (ADR 0073).
component Bar({output})
  state open = false
  state hot = false
  state wide = false
  Row { paint = [Fill(#000000)], gap = 6px,
    Text { text = \"{output}\", size = 16px },
    Text {
      text = \"panel\",
      on_click = fn() open = not open end,
      on_hover = fn(h) hot = h end,
      padding = 4px, radius = 4px, color = #ffffff, paint = [Fill(#333333)],
      hover = { paint = [Fill(#4c566a)] }, pressed = { paint = [Fill(#64748b)] },
    },
    Text {
      text = \"margin\",
      on_click = fn() wide = not wide end,
      padding = 4px, radius = 4px, color = #ffffff, paint = [Fill(#333333)],
    },
    if open then
      Panel { position = TopRight, margin = if wide then 20px else 8px end, width = 100px, height = 50px, paint = [Fill(#ff00ff)] },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
";

/// The colour of the panel of `PANEL_SHELL`.
const MAGENTA: [u8; 3] = [0xff, 0x00, 0xff];

#[test]
fn a_panel_maps_on_open_and_unmaps_on_close_on_sway() {
    for tool in ["sway", "grim", "timeout"] {
        if !on_path(tool) {
            eprintln!("skipped: `{tool}` is not on PATH; the Wayland test runs in the devshell (`nix develop`)");
            return;
        }
    }
    for backend in BACKENDS {
        panel_on(backend);
    }
}

/// The focused workspace's rectangle, as sway reports it (`get_workspaces`).
fn workspace_rect(sway: &Sway) -> Json {
    let workspaces: Json =
        serde_json::from_str(&sway.msg(&["-t", "get_workspaces"])).expect("sway lists its workspaces");
    workspaces
        .as_array()
        .expect("a list of workspaces")
        .iter()
        .find(|ws| ws["focused"] == true)
        .expect("a focused workspace")["rect"]
        .clone()
}

/// The box (x0, y0, x1, y1), inclusive, of the magenta pixels of a screenshot of HEADLESS-1; None when there are none.
fn magenta_box(sway: &Sway, file: &Path) -> Option<(usize, usize, usize, usize)> {
    sway.grim("HEADLESS-1", "ppm", file);
    let bytes = fs::read(file).expect("the screenshot is read");
    let (width, height, data) = read_ppm(&bytes);
    let mut found: Option<(usize, usize, usize, usize)> = None;
    for y in 0..height {
        for x in 0..width {
            if pixel(data, width, x, y) == MAGENTA {
                found = Some(match found {
                    None => (x, y, x, y),
                    Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
                });
            }
        }
    }
    found
}

/// The panel of `PANEL_SHELL` on `backend`: a click on its button maps the panel as a `panel` surface, drawn at the top
/// right, 8 px in and below the bar; the workspace keeps its rectangle (no space reserved); a second click unmaps it (#120).
fn panel_on(backend: &str) {
    let base = std::env::temp_dir().join(format!("kachel-sway-{}-p{backend}", std::process::id()));
    let sway = Sway::start(&base.join("run"));
    let shell = base.join("main.kl");
    fs::write(&shell, PANEL_SHELL).expect("the shell is written");
    let (socket, kachel) = run_shell(&sway, &base, backend, &shell);
    let shot = base.join("panel.ppm");
    // The bar is on the screenshot before the pointer is used, as in the bar test: its first frame is shown then.
    wait_for("the bar to be on the screenshot", || {
        sway.grim("HEADLESS-1", "ppm", &shot);
        let bytes = fs::read(&shot).expect("the screenshot is read");
        let (width, _, data) = read_ppm(&bytes);
        pixel(data, width, 2, 2) == [0, 0, 0]
    });
    let desktop = workspace_rect(&sway);

    // Before the click: no panel, and nothing magenta on the output.
    assert!(surfaces(&socket).get("panel-1").is_none(), "there is no panel before the click");
    assert_eq!(magenta_box(&sway, &shot), None, "no panel is drawn before the click");

    // The click on the button (hover, press, release, as in the bar test) opens the panel.
    let tree = surfaces(&socket);
    let button = find_button(&tree["bar-HEADLESS-1"]["root"]).expect("the bar has a button");
    let (x, y) = (
        button["bounds"]["x"].as_f64().expect("x") + button["bounds"]["w"].as_f64().expect("w") / 2.0,
        button["bounds"]["y"].as_f64().expect("y") + button["bounds"]["h"].as_f64().expect("h") / 2.0,
    );
    let mut pointer = VirtualPointer::connect(&sway.dir, &sway.display);
    pointer.move_to(x as u32, y as u32, OUTPUT_SIZE);
    // The pointer enters the bar before the button is pressed: the press needs the enter to be handled first.
    sleep(Duration::from_millis(300));
    wait_for("the button to be hovered", || button_state(&socket) == Some((true, false)));
    pointer.press();
    wait_for("the button to be pressed", || button_state(&socket) == Some((true, true)));
    pointer.release();
    wait_for("the panel to map", || try_surfaces(&socket).is_some_and(|s| s.get("panel-1").is_some()));
    assert_eq!(surfaces(&socket)["panel-1"]["kind"], "panel", "the panel is a panel surface");
    wait_for("the panel to be drawn", || magenta_box(&sway, &shot).is_some());
    let (x0, y0, x1, y1) = magenta_box(&sway, &shot).expect("the panel is drawn");
    eprintln!("{backend}: the panel is drawn at x {x0}..={x1}, y {y0}..={y1}");
    assert_eq!((x1 - x0 + 1, y1 - y0 + 1), (100, 50), "the panel is 100 by 50 px");
    assert_eq!(x1, 800 - 8 - 1, "the panel is 8 px in from the right edge");
    assert_eq!(y0, 30 + 8, "the panel is 8 px below the bar");
    assert_eq!(workspace_rect(&sway), desktop, "the panel reserves no space");

    // A change of the margin alone (the size stays 100 by 50) is drawn at the new place: the compositor sends no configure
    // for it when the size is the same, so the panel must not wait for one (#182). The margin button is the second button.
    let (mx, my) = bar_button_centre(&socket, 1);
    click_at(&mut pointer, (mx, my));
    wait_for("the panel to be drawn at the wider margin", || {
        magenta_box(&sway, &shot).is_some_and(|(_, y0, x1, _)| x1 == 800 - 20 - 1 && y0 == 30 + 20)
    });
    let (x0, y0, x1, y1) = magenta_box(&sway, &shot).expect("the panel is drawn");
    assert_eq!((x1 - x0 + 1, y1 - y0 + 1), (100, 50), "the panel keeps its size with the margin change");
    assert_eq!(x1, 800 - 20 - 1, "the panel is 20 px in from the right edge");
    assert_eq!(y0, 30 + 20, "the panel is 20 px below the bar");

    // A second click unmaps it: the surface is gone, and nothing magenta is left. The pointer goes back to the panel's button.
    pointer.move_to(x as u32, y as u32, OUTPUT_SIZE);
    sleep(Duration::from_millis(300));
    wait_for("the button to be hovered again", || button_state(&socket) == Some((true, false)));
    pointer.press();
    wait_for("the button to be pressed again", || button_state(&socket) == Some((true, true)));
    pointer.release();
    wait_for("the panel to unmap", || try_surfaces(&socket).is_some_and(|s| s.get("panel-1").is_none()));
    wait_for("the panel to leave the screenshot", || magenta_box(&sway, &shot).is_none());
    assert_eq!(workspace_rect(&sway), desktop, "the workspace is the same after the panel closed");

    drop(kachel);
    drop(sway);
    let _ = fs::remove_dir_all(&base);
}

/// A bar with one toggle button per keyboard mode (#116). Each button opens a panel with that `keyboard` mode, whose
/// `on_key` records the last key (`seen_*`) and the text it produced (`typed_*`) in the state of the bar. The panel's button
/// is the click target that gives an on-demand panel the focus.
const KEYS_SHELL: &str = "import \"kachel/shell\"

component Bar({output})
  state open_exclusive = false
  state open_on_demand = false
  state open_never = false
  state seen_exclusive = \"none\"
  state typed_exclusive = \"\"
  state seen_on_demand = \"none\"
  state typed_on_demand = \"\"
  state seen_never = \"none\"
  state typed_never = \"\"
  Row { gap = 6px,
    Text { text = \"exclusive\", on_click = fn() open_exclusive = not open_exclusive end, padding = 4px, color = #ffffff, paint = [Fill(#333333)] },
    Text { text = \"on demand\", on_click = fn() open_on_demand = not open_on_demand end, padding = 4px, color = #ffffff, paint = [Fill(#333333)] },
    Text { text = \"never\", on_click = fn() open_never = not open_never end, padding = 4px, color = #ffffff, paint = [Fill(#333333)] },
    if open_exclusive then
      Panel { position = TopRight, margin = 8px, keyboard = Exclusive,
        on_key = fn(k)
          seen_exclusive = k.name
          typed_exclusive = k.text
          true
        end,
        Text { text = seen_exclusive, on_click = fn() end, width = 160px, height = 50px, color = #ffffff, paint = [Fill(#333333)] },
      },
    end,
    if open_on_demand then
      Panel { position = TopRight, margin = 8px, keyboard = OnDemand,
        on_key = fn(k)
          seen_on_demand = k.name
          typed_on_demand = k.text
          true
        end,
        Text { text = seen_on_demand, on_click = fn() end, width = 160px, height = 50px, color = #ffffff, paint = [Fill(#333333)] },
      },
    end,
    if open_never then
      Panel { position = TopRight, margin = 8px, keyboard = Never,
        on_key = fn(k)
          seen_never = k.name
          typed_never = k.text
          true
        end,
        Text { text = seen_never, on_click = fn() end, width = 160px, height = 50px, color = #ffffff, paint = [Fill(#333333)] },
      },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
";

#[test]
fn keyboard_focus_follows_the_keyboard_mode_on_sway() {
    for tool in ["sway", "grim", "timeout", "wtype"] {
        if !on_path(tool) {
            eprintln!("skipped: `{tool}` is not on PATH; the Wayland test runs in the devshell (`nix develop`)");
            return;
        }
    }
    for backend in BACKENDS {
        keys_on(backend);
    }
}

/// The buttons of a scene, depth first.
fn buttons<'j>(node: &'j Json, out: &mut Vec<&'j Json>) {
    if is_button(node) {
        out.push(node);
    }
    for child in node["children"].as_array().into_iter().flatten() {
        buttons(child, out);
    }
}

/// The centre of the `index`-th button of `bar-HEADLESS-1`, in output coordinates (the bar is at the top).
fn bar_button_centre(socket: &Path, index: usize) -> (u32, u32) {
    let tree = surfaces(socket);
    let mut found = Vec::new();
    buttons(&tree["bar-HEADLESS-1"]["root"], &mut found);
    let button = found[index];
    let x = button["bounds"]["x"].as_f64().expect("x") + button["bounds"]["w"].as_f64().expect("w") / 2.0;
    let y = button["bounds"]["y"].as_f64().expect("y") + button["bounds"]["h"].as_f64().expect("h") / 2.0;
    (x as u32, y as u32)
}

/// The centre, in output coordinates, of the first text `text` in the scene `node`, depth first.
fn drag_text_centre(node: &Json, text: &str) -> Option<(u32, u32)> {
    if node["type"] == "Text" && node["props"]["text"] == text {
        let bounds = &node["bounds"];
        let x = bounds["x"].as_f64()? + bounds["w"].as_f64()? / 2.0;
        let y = bounds["y"].as_f64()? + bounds["h"].as_f64()? / 2.0;
        return Some((x as u32, y as u32));
    }
    node["children"].as_array()?.iter().find_map(|child| drag_text_centre(child, text))
}

/// A click at `at` on the output: a move, a pause for the enter, then press and release.
fn click_at(pointer: &mut VirtualPointer, at: (u32, u32)) {
    pointer.move_to(at.0, at.1, OUTPUT_SIZE);
    sleep(Duration::from_millis(300));
    pointer.press();
    pointer.release();
}

/// The centre of the panel of `KEYS_SHELL` at the top right: 160 by 50 px, 8 px in from the right edge and 8 px below the
/// bar (30 px), on the output of 800 px.
const KEYS_PANEL_CENTRE: (u32, u32) = (800 - 8 - 80, 30 + 8 + 25);

/// The state `key` of the bar of `KEYS_SHELL`, as text; None while the inspector cannot answer.
fn bar_state(socket: &Path, key: &str) -> Option<String> {
    try_inspect(socket, &["state.get", "path=Bar"])?["state"][key].as_str().map(str::to_string)
}

/// `wtype` with `args` on the display of `sway`, within ten seconds. `-s 500` makes wtype wait 500 ms (its virtual keyboard
/// stays on the seat); without it the client got no keys in the test, as the keyboard was gone before the client saw it.
fn type_keys(sway: &Sway, args: &[&str]) {
    let status = Command::new("timeout")
        .arg("10")
        .arg("wtype")
        .args(["-s", "500"])
        .args(args)
        .env("XDG_RUNTIME_DIR", &sway.dir)
        .env("WAYLAND_DISPLAY", &sway.display)
        .status()
        .expect("wtype runs");
    assert!(status.success(), "wtype {args:?} failed");
}

/// The keyboard focus per keyboard mode of a panel (#116, ADR 0071) on `backend`: an exclusive panel takes the keys
/// without a click; an on-demand one takes them after a click into it; a never one takes none, even after a click.
fn keys_on(backend: &str) {
    let base = std::env::temp_dir().join(format!("kachel-sway-{}-k{backend}", std::process::id()));
    let sway = Sway::start(&base.join("run"));
    let shell = base.join("main.kl");
    fs::write(&shell, KEYS_SHELL).expect("the shell is written");
    let (socket, kachel) = run_shell(&sway, &base, backend, &shell);
    let mut pointer = VirtualPointer::connect(&sway.dir, &sway.display);

    // Exclusive: the panel takes the keys without a click; the layout gives `a` as name and text.
    click_at(&mut pointer, bar_button_centre(&socket, 0));
    wait_for("the exclusive panel to map", || try_surfaces(&socket).is_some_and(|s| s.get("panel-1").is_some()));
    type_keys(&sway, &["-k", "Down"]);
    wait_for("the exclusive panel to get Down", || bar_state(&socket, "seen_exclusive").as_deref() == Some("Down"));
    type_keys(&sway, &["a"]);
    wait_for("the exclusive panel to get a", || bar_state(&socket, "seen_exclusive").as_deref() == Some("a"));
    assert_eq!(bar_state(&socket, "typed_exclusive").as_deref(), Some("a"), "the text of a is a");
    click_at(&mut pointer, bar_button_centre(&socket, 0));
    wait_for("the exclusive panel to unmap", || try_surfaces(&socket).is_some_and(|s| s.get("panel-1").is_none()));

    // On demand: after a click into the panel, Down reaches it.
    click_at(&mut pointer, bar_button_centre(&socket, 1));
    wait_for("the on-demand panel to map", || try_surfaces(&socket).is_some_and(|s| s.get("panel-2").is_some()));
    click_at(&mut pointer, KEYS_PANEL_CENTRE);
    type_keys(&sway, &["-k", "Down"]);
    wait_for("the on-demand panel to get Down after a click", || {
        bar_state(&socket, "seen_on_demand").as_deref() == Some("Down")
    });
    click_at(&mut pointer, bar_button_centre(&socket, 1));
    wait_for("the on-demand panel to unmap", || try_surfaces(&socket).is_some_and(|s| s.get("panel-2").is_none()));

    // Never: a click into the panel gives it no keys; Down does not reach it.
    click_at(&mut pointer, bar_button_centre(&socket, 2));
    wait_for("the never panel to map", || try_surfaces(&socket).is_some_and(|s| s.get("panel-3").is_some()));
    click_at(&mut pointer, KEYS_PANEL_CENTRE);
    type_keys(&sway, &["-k", "Down"]);
    sleep(Duration::from_millis(500));
    assert_eq!(bar_state(&socket, "seen_never").as_deref(), Some("none"), "a never panel gets no keys");
    click_at(&mut pointer, bar_button_centre(&socket, 2));
    wait_for("the never panel to unmap", || try_surfaces(&socket).is_some_and(|s| s.get("panel-3").is_none()));

    drop(kachel);
    drop(sway);
    let _ = fs::remove_dir_all(&base);
}

/// A bar with a button that opens an exclusive panel: its `TextField` has `autofocus`, so it takes the keys at once, and
/// its `on_change` keeps the text in the bar's state `typed` (ADR 0101, points 8 and 11).
const TEXT_SHELL: &str = "import \"kachel/shell\"

component Bar({output})
  state open = false
  state typed = \"\"
  Row { gap = 6px,
    Text { text = \"type\", on_click = fn() open = not open end, padding = 4px, color = #ffffff, paint = [Fill(#333333)] },
    if open then
      Panel { position = TopRight, margin = 8px, keyboard = Exclusive,
        TextField { id = \"field\", text = typed, width = 200px, autofocus = true, on_change = fn(t) typed = t end },
      },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
";

#[test]
fn a_text_field_takes_the_typed_text_on_sway() {
    for tool in ["sway", "grim", "timeout", "wtype"] {
        if !on_path(tool) {
            eprintln!("skipped: `{tool}` is not on PATH; the Wayland test runs in the devshell (`nix develop`)");
            return;
        }
    }
    for backend in BACKENDS {
        text_on(backend);
    }
}

/// The text of an `autofocus` field of an exclusive panel: an umlaut comes in as typed, and a dead key with `e` gives
/// `é`. The locale of the kachel process is `C.UTF-8` when the system has it, else `en_US.UTF-8` (ADR 0101, point 11).
fn text_on(backend: &str) {
    let base = std::env::temp_dir().join(format!("kachel-sway-{}-t{backend}", std::process::id()));
    let sway = Sway::start(&base.join("run"));
    let shell = base.join("main.kl");
    fs::write(&shell, TEXT_SHELL).expect("the shell is written");
    let socket = base.join("inspect.sock");
    let kachel = spawn_kachel_in(&sway, &base, backend, &shell, Stdio::null(), Some(locale(&sway)));
    wait_for("the bar of HEADLESS-1 to be drawn", || {
        try_surfaces(&socket).is_some_and(|s| s.get("bar-HEADLESS-1").is_some_and(|bar| bar.get("root").is_some()))
    });
    let mut pointer = VirtualPointer::connect(&sway.dir, &sway.display);
    click_at(&mut pointer, bar_button_centre(&socket, 0));
    wait_for("the panel with the field to map", || try_surfaces(&socket).is_some_and(|s| s.get("panel-1").is_some()));

    type_keys(&sway, &["\u{fc}"]);
    wait_for("the field to get the umlaut", || bar_state(&socket, "typed").as_deref() == Some("\u{fc}"));
    type_keys(&sway, &["-k", "dead_acute", "-k", "e"]);
    wait_for("the field to get the dead key and e", || bar_state(&socket, "typed").as_deref() == Some("\u{fc}\u{e9}"));

    drop(kachel);
    drop(sway);
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn a_text_field_copies_and_pastes_through_the_clipboard_on_sway() {
    for tool in ["sway", "grim", "timeout", "wtype", "wl-copy", "wl-paste"] {
        if !on_path(tool) {
            eprintln!("skipped: `{tool}` is not on PATH; the Wayland test runs in the devshell (`nix develop`)");
            return;
        }
    }
    for backend in BACKENDS {
        clipboard_on(backend);
    }
}

/// The clipboard of a text field on `backend` (ADR 0101, #255, points 10 to 12). A text that `wl-copy` sets comes in
/// with Ctrl+V, a newline as a space. Ctrl+C gives the field's text to `wl-paste`, and a paste of our own copy comes
/// from memory. Ctrl+X empties the field and keeps its text on the clipboard. Another `wl-copy` takes the clipboard
/// over. The inspector's `clipboard.get` and `clipboard.set` are refused with E0043.
fn clipboard_on(backend: &str) {
    let base = std::env::temp_dir().join(format!("kachel-sway-{}-c{backend}", std::process::id()));
    let sway = Sway::start(&base.join("run"));
    let shell = base.join("main.kl");
    fs::write(&shell, TEXT_SHELL).expect("the shell is written");
    let socket = base.join("inspect.sock");
    let kachel = spawn_kachel_in(&sway, &base, backend, &shell, Stdio::null(), Some(locale(&sway)));
    wait_for("the bar of HEADLESS-1 to be drawn", || {
        try_surfaces(&socket).is_some_and(|s| s.get("bar-HEADLESS-1").is_some_and(|bar| bar.get("root").is_some()))
    });
    let mut pointer = VirtualPointer::connect(&sway.dir, &sway.display);
    click_at(&mut pointer, bar_button_centre(&socket, 0));
    wait_for("the panel with the field to map", || try_surfaces(&socket).is_some_and(|s| s.get("panel-1").is_some()));

    // 1. The text of another client: its newline is one space in the field.
    let _first = wl_copy(&sway, "eins\nzwei");
    wait_for("the clipboard to hold the text of wl-copy", || wl_paste(&sway).as_deref() == Some("eins\nzwei"));
    type_keys(&sway, &["-M", "ctrl", "v", "-m", "ctrl"]);
    wait_for("the field to take the text as one line", || bar_state(&socket, "typed").as_deref() == Some("eins zwei"));

    // 2. Ctrl+C copies the field's text, which wl-paste reads through a pipe of kachel. A later paste is our own copy.
    type_keys(&sway, &["-M", "ctrl", "a", "-m", "ctrl"]);
    type_keys(&sway, &["-M", "ctrl", "c", "-m", "ctrl"]);
    wait_for("the clipboard to hold the text of the field", || wl_paste(&sway).as_deref() == Some("eins zwei"));
    type_keys(&sway, &["-k", "End"]);
    type_keys(&sway, &["-M", "ctrl", "v", "-m", "ctrl"]);
    wait_for("the field to take our own text", || bar_state(&socket, "typed").as_deref() == Some("eins zweieins zwei"));

    // 3. Ctrl+X empties the field and keeps the cut text on the clipboard.
    type_keys(&sway, &["-M", "ctrl", "a", "-m", "ctrl"]);
    type_keys(&sway, &["-M", "ctrl", "x", "-m", "ctrl"]);
    wait_for("the field to be emptied by the cut", || bar_state(&socket, "typed").as_deref() == Some(""));
    wait_for("the clipboard to hold the cut text", || wl_paste(&sway).as_deref() == Some("eins zweieins zwei"));

    // 4. Another wl-copy takes the clipboard over, and the paste brings its text.
    let _second = wl_copy(&sway, "drei");
    wait_for("the clipboard to hold the text of the second wl-copy", || wl_paste(&sway).as_deref() == Some("drei"));
    type_keys(&sway, &["-M", "ctrl", "v", "-m", "ctrl"]);
    wait_for("the field to take the text of the second wl-copy", || {
        bar_state(&socket, "typed").as_deref() == Some("drei")
    });

    // 5. The clipboard here belongs to the user: the inspector neither reads nor changes it.
    for args in [&["clipboard.get"][..], &["clipboard.set", "text=vier"]] {
        let out = Command::new(KACHEL)
            .args(["inspect", "--socket"])
            .arg(&socket)
            .args(args)
            .output()
            .expect("kachel inspect runs");
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(!out.status.success() && said.contains("E0043"), "{args:?} is refused on a display: {said}");
        assert!(!said.contains("drei"), "the refusal does not show the clipboard: {said}");
    }
    assert_eq!(wl_paste(&sway).as_deref(), Some("drei"), "the clipboard is as it was");

    drop(kachel);
    drop(sway);
    let _ = fs::remove_dir_all(&base);
}

/// `wl-copy --foreground TEXT` on the display of `sway`: the child serves the clipboard until another client takes it,
/// and it is killed with the test, also on a panic.
fn wl_copy(sway: &Sway, text: &str) -> Process {
    Process(
        Command::new("wl-copy")
            .arg("--foreground")
            .arg(text)
            .env("XDG_RUNTIME_DIR", &sway.dir)
            .env("WAYLAND_DISPLAY", &sway.display)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("wl-copy runs"),
    )
}

/// The text of the clipboard by `wl-paste --no-newline` on the display of `sway`, within ten seconds; None when the
/// clipboard holds none, or when it fails.
fn wl_paste(sway: &Sway) -> Option<String> {
    let out = Command::new("timeout")
        .arg("10")
        .arg("wl-paste")
        .arg("--no-newline")
        .env("XDG_RUNTIME_DIR", &sway.dir)
        .env("WAYLAND_DISPLAY", &sway.display)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The locale of the kachel process of the sway tests: `C.UTF-8` when the system has it, else `en_US.UTF-8`.
fn locale(sway: &Sway) -> &'static str {
    let listed = Command::new("locale").arg("-a").env("XDG_RUNTIME_DIR", &sway.dir).output();
    let has_c =
        listed.is_ok_and(|out| String::from_utf8_lossy(&out.stdout).lines().any(|l| l == "C.utf8" || l == "C.UTF-8"));
    if has_c {
        "C.UTF-8"
    } else {
        "en_US.UTF-8"
    }
}

/// A bar at the bottom of each output with a button that opens a popup (#119). The popup is 80 by 40 px, magenta, placed below
/// the button: at the bottom edge of the output it flips above the bar. Its `on_dismiss` closes it and its `on_key` records
/// the last key, which the bar's text shows. A second button opens a panel with an exclusive keyboard, whose button opens a
/// popup with the same `on_key`: a popup of a layer surface gets no keyboard focus from sway, so its keys go through the panel.
const POPUP_SHELL: &str = "import \"kachel/shell\"

component Bar({output})
  state open = false
  state keys_open = false
  state keys_menu = false
  state last = \"none\"
  Row { paint = [Fill(#000000)], gap = 6px,
    Box {
      Text { text = \"menu\", on_click = fn() open = true end, padding = 4px, color = #ffffff, paint = [Fill(#333333)] },
      if open then
        Popup { placement = Below, offset = 4px,
          on_dismiss = fn()
            open = false
          end,
          on_key = fn(k)
            last = k.name
            true
          end,
          width = 80px, height = 40px, paint = [Fill(#ff00ff)] },
      end,
    },
    Text {
      text = \"keys\", on_click = fn() keys_open = not keys_open end, padding = 4px, color = #ffffff,
      paint = [Fill(#333333)],
    },
    Text { text = last, size = 16px },
    if keys_open then
      Panel { position = TopRight, margin = 8px, keyboard = Exclusive,
        Box {
          Text {
            text = \"menu\", on_click = fn() keys_menu = true end, padding = 4px, color = #ffffff, paint = [Fill(#333333)],
          },
          if keys_menu then
            Popup { placement = Below, offset = 4px,
              on_dismiss = fn()
                keys_menu = false
              end,
              on_key = fn(k)
                last = k.name
                true
              end,
              width = 80px, height = 40px, paint = [Fill(#ff00ff)] },
          end,
        },
      },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Bottom, height = 30px}, Bar {output = o.name}) end)
end
";

#[test]
fn a_popup_flips_takes_keys_and_is_dismissed_on_sway() {
    for tool in ["sway", "grim", "timeout", "wtype"] {
        if !on_path(tool) {
            eprintln!("skipped: `{tool}` is not on PATH; the Wayland test runs in the devshell (`nix develop`)");
            return;
        }
    }
    for backend in BACKENDS {
        popup_on(backend);
    }
}

/// The boolean state `key` of the bar of `POPUP_SHELL`; None while the inspector cannot answer.
fn bar_flag(socket: &Path, key: &str) -> Option<bool> {
    try_inspect(socket, &["state.get", "path=Bar"])?["state"][key].as_bool()
}

/// The popup of `POPUP_SHELL` on `backend` (#119): a click on its button opens it as a popup surface of the bar, flipped above
/// the bar and drawn 4 px above it; an outside click on the desktop dismisses it (popup_done); a click on the bar outside the
/// popup dismisses it too (ADR 0072 point 9); and the keys of a panel with an exclusive keyboard reach the popup in the panel.
fn popup_on(backend: &str) {
    let base = std::env::temp_dir().join(format!("kachel-sway-{}-o{backend}", std::process::id()));
    let sway = Sway::start(&base.join("run"));
    let shell = base.join("main.kl");
    fs::write(&shell, POPUP_SHELL).expect("the shell is written");
    let (socket, kachel) = run_shell(&sway, &base, backend, &shell);
    let shot = base.join("popup.ppm");
    // The bar is at the bottom of the 600 px output: its top is at 570.
    const BAR_TOP: usize = 570;
    wait_for("the bar to be on the screenshot", || {
        sway.grim("HEADLESS-1", "ppm", &shot);
        let bytes = fs::read(&shot).expect("the screenshot is read");
        let (width, height, data) = read_ppm(&bytes);
        height == 600 && pixel(data, width, 2, 599) == [0, 0, 0]
    });
    let mut pointer = VirtualPointer::connect(&sway.dir, &sway.display);
    // `bar_button_centre` is relative to the bar, which is at the bottom here: its top is the output's y 570.
    let (menu_x, menu_y) = bar_button_centre(&socket, 0);
    let menu = (menu_x, menu_y + BAR_TOP as u32);

    // The click on the button opens the popup, which is a popup surface of the bar, flipped above it.
    assert!(surfaces(&socket).get("popup-1").is_none(), "there is no popup before the click");
    click_at(&mut pointer, menu);
    wait_for("the popup to map", || try_surfaces(&socket).is_some_and(|s| s.get("popup-1").is_some()));
    let tree = surfaces(&socket);
    assert_eq!(tree["popup-1"]["kind"], "popup", "the popup is a popup surface");
    assert_eq!(tree["popup-1"]["parent"], "bar-HEADLESS-1", "the parent of the popup is the bar");
    // The button is at y 2 of the bar (scene), so the flipped popup sits 4 px above its top: y = 2 - (4 + 40) = -42.
    assert_eq!(
        tree["popup-1"]["position"]["y"].as_f64(),
        Some(-42.0),
        "Below at the bottom edge flips above: y = 2 - (4 + 40)"
    );
    let mut boxed = None;
    wait_for("the popup to be drawn", || {
        boxed = magenta_box(&sway, &shot);
        boxed.is_some()
    });
    let (x0, y0, x1, y1) = boxed.expect("the popup is drawn");
    eprintln!("{backend}: the popup is drawn at x {x0}..={x1}, y {y0}..={y1}");
    assert_eq!((x1 - x0 + 1, y1 - y0 + 1), (80, 40), "the popup is 80 by 40 px");
    assert_eq!(y1 + 1 + 4, BAR_TOP + 2, "the popup's bottom is 4 px above the button's top (the bar's y 2)");

    // An outside click on the desktop (no surface there) dismisses the popup: sway sends popup_done.
    click_at(&mut pointer, (400, 300));
    wait_for("the popup to close on an outside click", || bar_flag(&socket, "open") == Some(false));
    wait_for("the popup to be gone", || try_surfaces(&socket).is_some_and(|s| s.get("popup-1").is_none()));

    // Opened again, a click on the bar's own text (outside the popup) dismisses it.
    click_at(&mut pointer, menu);
    wait_for("the popup to map again", || try_surfaces(&socket).is_some_and(|s| s.get("popup-2").is_some()));
    let text = find_node(&surfaces(&socket)["bar-HEADLESS-1"]["root"], "Text").expect("the bar has its text").clone();
    let at = (
        text["bounds"]["x"].as_f64().expect("x") + text["bounds"]["w"].as_f64().expect("w") / 2.0,
        text["bounds"]["y"].as_f64().expect("y") + text["bounds"]["h"].as_f64().expect("h") / 2.0,
    );
    click_at(&mut pointer, (at.0 as u32, at.1 as u32 + BAR_TOP as u32));
    wait_for("the popup to close on a click on the bar", || bar_flag(&socket, "open") == Some(false));
    wait_for("the second popup to be gone", || try_surfaces(&socket).is_some_and(|s| s.get("popup-2").is_none()));

    // The keys: the keyboard is on the exclusive panel, and the popup in it takes them through its panel (#119).
    let (keys_x, keys_y) = bar_button_centre(&socket, 1);
    click_at(&mut pointer, (keys_x, keys_y + BAR_TOP as u32));
    wait_for("the panel to map", || try_surfaces(&socket).is_some_and(|s| s.get("panel-1").is_some()));
    let panel = surfaces(&socket)["panel-1"].clone();
    let button = find_button(&panel["root"]).expect("the panel has its button").clone();
    let px = panel["position"]["x"].as_f64().expect("x")
        + button["bounds"]["x"].as_f64().expect("x")
        + button["bounds"]["w"].as_f64().expect("w") / 2.0;
    let py = panel["position"]["y"].as_f64().expect("y")
        + button["bounds"]["y"].as_f64().expect("y")
        + button["bounds"]["h"].as_f64().expect("h") / 2.0;
    click_at(&mut pointer, (px as u32, py as u32));
    wait_for("the popup in the panel to map", || try_surfaces(&socket).is_some_and(|s| s.get("popup-3").is_some()));
    type_keys(&sway, &["-k", "Down"]);
    wait_for("the popup in the panel to get Down", || bar_state(&socket, "last").as_deref() == Some("Down"));

    drop(kachel);
    drop(sway);
    let _ = fs::remove_dir_all(&base);
}

/// A bar whose button opens an on-demand panel with an `on_dismiss`, which counts its runs (#125).
const DISMISS_SHELL: &str = "import \"kachel/shell\"

component Bar({output})
  state open = false
  state dismissed = \"0\"
  state runs = 0
  Row {
    Text { text = \"panel\", on_click = fn() open = not open end, padding = 4px, color = #ffffff, paint = [Fill(#333333)] },
    if open then
      Panel { position = TopRight, margin = 8px, keyboard = OnDemand,
        on_dismiss = fn()
          open = false
          runs = runs + 1
          dismissed = \"{runs}\"
        end,
        Text { text = \"x\", on_click = fn() end, width = 160px, height = 50px, color = #ffffff, paint = [Fill(#333333)] },
      },
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
";

#[test]
fn a_panel_with_on_dismiss_closes_when_it_loses_the_focus_on_sway() {
    for tool in ["sway", "grim", "timeout", "wtype"] {
        if !on_path(tool) {
            eprintln!("skipped: `{tool}` is not on PATH; the Wayland test runs in the devshell (`nix develop`)");
            return;
        }
    }
    for backend in BACKENDS {
        dismiss_on(backend);
    }
}

/// The panel of `DISMISS_SHELL` on `backend` (#125): once it has the keyboard focus (sway gives it on a click into it), Escape
/// dismisses it; a panel that has the focus and loses it to an exclusive surface of another client is dismissed; and a click on
/// the bar's button dismisses it once, without opening it again.
fn dismiss_on(backend: &str) {
    let base = std::env::temp_dir().join(format!("kachel-sway-{}-d{backend}", std::process::id()));
    let sway = Sway::start(&base.join("run"));
    let shell = base.join("main.kl");
    fs::write(&shell, DISMISS_SHELL).expect("the shell is written");
    let (socket, kachel) = run_shell(&sway, &base, backend, &shell);
    let mut pointer = VirtualPointer::connect(&sway.dir, &sway.display);
    let open = |pointer: &mut VirtualPointer, name: &str| {
        click_at(pointer, bar_button_centre(&socket, 0));
        wait_for("the panel to map", || try_surfaces(&socket).is_some_and(|s| s.get(name).is_some()));
        click_at(pointer, KEYS_PANEL_CENTRE);
    };
    let dismissed = |count: &str, name: &str| {
        wait_for(&format!("{name} to be dismissed"), || bar_state(&socket, "dismissed").as_deref() == Some(count));
        wait_for("the panel to unmap", || try_surfaces(&socket).is_some_and(|s| s.get(name).is_none()));
    };

    open(&mut pointer, "panel-1");
    type_keys(&sway, &["-k", "Escape"]);
    dismissed("1", "panel-1");

    // Another client takes the keyboard: a second shell whose panel is exclusive. The seat has a keyboard, and so a focus to
    // lose, only while a `wtype` runs: this one sleeps through the step.
    let keyboard = Process(
        Command::new("wtype")
            .args(["-s", "60000"])
            .env("XDG_RUNTIME_DIR", &sway.dir)
            .env("WAYLAND_DISPLAY", &sway.display)
            .spawn()
            .expect("wtype runs"),
    );
    sleep(Duration::from_millis(300));
    open(&mut pointer, "panel-2");
    // It has a directory of its own: a `.kl` file below `base` would reload the first shell.
    let other = std::env::temp_dir().join(format!("kachel-sway-{}-e{backend}", std::process::id()));
    fs::create_dir_all(&other).expect("a directory");
    let taker = other.join("main.kl");
    let program = DISMISS_SHELL
        .replace("state open = false", "state open = true")
        .replace("keyboard = OnDemand", "keyboard = Exclusive")
        .replace("anchor = Top", "anchor = Bottom");
    fs::write(&taker, program).expect("the other shell is written");
    let (_, second) = run_shell(&sway, &other, backend, &taker);
    dismissed("2", "panel-2");
    drop(second);
    drop(keyboard);
    let _ = fs::remove_dir_all(&other);

    open(&mut pointer, "panel-3");
    click_at(&mut pointer, bar_button_centre(&socket, 0));
    dismissed("3", "panel-3");
    sleep(Duration::from_millis(500));
    assert_eq!(bar_flag(&socket, "open"), Some(false), "the click that dismissed the panel does not open it again");
    assert_eq!(bar_state(&socket, "dismissed").as_deref(), Some("3"), "one click dismisses once");

    drop(kachel);
    drop(sway);
    let _ = fs::remove_dir_all(&base);
}

/// A bar and a panel that has the keyboard. `busy` prints more than a pipe holds, so its handler blocks until the test reads
/// the pipe. The panel's box moves for ten seconds from the first `start` on. The bar's `a` and `b` fade on hover.
const BUSY_SHELL: &str = "import \"kachel/shell\"

component Bar({output})
  state moved = false
  state log = \"\"
  Row { gap = 6px,
    Text { text = \"start\", on_click = fn() moved = true end, padding = 4px, color = #ffffff },
    Text { text = \"busy\", padding = 4px, color = #ffffff,
      on_click = fn()
        var i = 0
        while i < 3000 do
          print(\"0123456789012345678901234567890123456789\")
          i = i + 1
        end
        log = log .. \"busy \"
      end },
    Text { text = \"a\", on_click = fn() log = log .. \"a \" end, padding = 4px, color = #ffffff,
      paint = [Fill(#333333)] ~ Linear(200ms), hover = { paint = [Fill(#4c566a)] } },
    Text { text = \"b\", on_click = fn() log = log .. \"b \" end, padding = 4px, color = #ffffff,
      paint = [Fill(#333333)] ~ Linear(200ms), hover = { paint = [Fill(#4c566a)] } },
    Panel { position = BottomRight, margin = 8px, keyboard = Exclusive,
      on_key = fn(k)
        log = log .. k.name .. \" \"
        true
      end,
      Box { width = 60px, height = 20px, paint = [Fill(#5599ff)],
        translate_x = if moved then 300px else 0px end ~ Linear(10s) },
    },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
";

#[test]
fn motion_and_hover_go_on_while_a_handler_is_busy_on_sway() {
    for tool in ["sway", "grim", "timeout", "wtype"] {
        if !on_path(tool) {
            eprintln!("skipped: `{tool}` is not on PATH; the Wayland test runs in the devshell (`nix develop`)");
            return;
        }
    }
    for backend in BACKENDS {
        busy_on(backend);
    }
}

/// The frame times (ms) in the frame log of `base` at which the surface `name` was presented.
fn presented_at(base: &Path, name: &str) -> Vec<i64> {
    let log = fs::read_to_string(base.join("frames.jsonl")).unwrap_or_default();
    log.lines()
        .filter_map(|line| serde_json::from_str::<Json>(line).ok())
        .filter(|frame| {
            let surfaces = frame["surfaces"].as_array().into_iter().flatten();
            surfaces.into_iter().any(|s| s["name"] == name && s["presented"] == true)
        })
        .filter_map(|frame| frame["t"].as_i64())
        .collect()
}

/// A handler that is blocked for two seconds (M7-03, ADR 0078): the panel's animation goes on, the bar's buttons take their
/// hover look, and the clicks and the key made meanwhile reach their handlers afterwards, in order.
fn busy_on(backend: &str) {
    let base = std::env::temp_dir().join(format!("kachel-sway-{}-b{backend}", std::process::id()));
    let sway = Sway::start(&base.join("run"));
    let shell = base.join("main.kl");
    fs::write(&shell, BUSY_SHELL).expect("the shell is written");
    let (socket, mut kachel) = run_shell_to(&sway, &base, backend, &shell, Stdio::piped());
    let mut printed = kachel.0.stdout.take().expect("the output of the shell is a pipe");
    let mut pointer = VirtualPointer::connect(&sway.dir, &sway.display);
    let [start, busy, a, b] = [0, 1, 2, 3].map(|index| bar_button_centre(&socket, index));

    click_at(&mut pointer, start);
    click_at(&mut pointer, busy);
    let blocked = Instant::now();
    sleep(Duration::from_millis(200));
    let panel_before = presented_at(&base, "panel-1").len();
    let bar_before = presented_at(&base, "bar-HEADLESS-1").len();
    click_at(&mut pointer, a);
    // More than one frame: the fade of the hover runs.
    wait_for("the hover of `a` to fade in", || presented_at(&base, "bar-HEADLESS-1").len() > bar_before + 3);
    type_keys(&sway, &["-k", "Down"]);
    click_at(&mut pointer, b);
    sleep(Duration::from_secs(2).saturating_sub(blocked.elapsed()));

    // Nothing has read the pipe, so the handler still blocks: what was drawn until now was drawn beside it.
    let panel = presented_at(&base, "panel-1");
    let during = &panel[panel_before..];
    let gap = during.windows(2).map(|pair| pair[1] - pair[0]).max().unwrap_or(i64::MAX);
    eprintln!("{backend}: {} frames of the panel while the handler blocked, the longest gap {gap} ms", during.len());
    assert!(during.len() > 20, "the animation goes on while the handler blocks: {} frames", during.len());
    assert!(gap < 500, "the animation does not stop while the handler blocks: {gap} ms without a frame");

    std::thread::spawn(move || std::io::copy(&mut printed.by_ref(), &mut std::io::sink()));
    wait_for("the handlers to run in order", || bar_state(&socket, "log").as_deref() == Some("busy a Down b "));

    drop(kachel);
    drop(sway);
    let _ = fs::remove_dir_all(&base);
}

/// A bar per output. `boom` blocks as `busy` of `BUSY_SHELL` does, and then panics. `log` keeps what the handlers wrote.
const SPECIAL_SHELL: &str = "import \"kachel/shell\"

component Bar({output})
  state log = \"\"
  Row { gap = 6px,
    Text { text = \"boom\", padding = 4px, color = #ffffff,
      on_click = fn()
        log = log .. \"boom \"
        var i = 0
        while i < 3000 do
          print(\"0123456789012345678901234567890123456789\")
          i = i + 1
        end
        panic(\"boom\")
      end },
    Text { text = \"a\", on_click = fn() log = log .. \"a \" end, padding = 4px, color = #ffffff },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
";

#[test]
fn a_panic_a_reload_and_a_lost_output_while_a_handler_is_busy_on_sway() {
    for tool in ["sway", "grim", "timeout"] {
        if !on_path(tool) {
            eprintln!("skipped: `{tool}` is not on PATH; the Wayland test runs in the devshell (`nix develop`)");
            return;
        }
    }
    for backend in BACKENDS {
        special_cases_on(backend);
    }
}

/// The size of the whole layout of the outputs of `sway`: a pointer position maps onto it.
fn layout_size(sway: &Sway) -> (u32, u32) {
    let outputs: Json = serde_json::from_str(&sway.msg(&["-t", "get_outputs", "-r"])).expect("sway lists its outputs");
    outputs.as_array().into_iter().flatten().fold((0, 0), |(w, h), output| {
        let rect = &output["rect"];
        let right = rect["x"].as_u64().unwrap_or(0) + rect["width"].as_u64().unwrap_or(0);
        let bottom = rect["y"].as_u64().unwrap_or(0) + rect["height"].as_u64().unwrap_or(0);
        (w.max(right as u32), h.max(bottom as u32))
    })
}

/// A click at `at` on a layout of `size`: a move, a pause for the enter, then press and release.
fn click_on(pointer: &mut VirtualPointer, at: (u32, u32), size: (u32, u32)) {
    pointer.move_to(at.0, at.1, size);
    sleep(Duration::from_millis(300));
    pointer.press();
    pointer.release();
}

/// Whether the scene `node` has a text node that shows `text`.
fn shows_text(node: &Json, text: &str) -> bool {
    node["props"]["text"].as_str() == Some(text)
        || node["children"].as_array().is_some_and(|children| children.iter().any(|child| shows_text(child, text)))
}

/// While a handler blocks, a button is clicked, an output goes away and the program is edited (M7-04, ADR 0078). Then the
/// handler panics: its write is undone and the panic is reported, the click runs, the bar of the output closes, and the reload
/// keeps the state.
fn special_cases_on(backend: &str) {
    let base = std::env::temp_dir().join(format!("kachel-sway-{}-s{backend}", std::process::id()));
    let sway = Sway::start(&base.join("run"));
    let shell = base.join("main.kl");
    fs::write(&shell, SPECIAL_SHELL).expect("the shell is written");
    let (socket, mut kachel) = run_shell_to(&sway, &base, backend, &shell, Stdio::piped());
    let mut printed = kachel.0.stdout.take().expect("the output of the shell is a pipe");
    let mut pointer = VirtualPointer::connect(&sway.dir, &sway.display);
    // The centres are read on HEADLESS-1 at the origin, which keeps its place when HEADLESS-2 is created to its right.
    let [boom, a] = [0, 1].map(|index| bar_button_centre(&socket, index));
    sway.msg(&["create_output"]);
    let second = |s: Json| s.get("bar-HEADLESS-2").is_some_and(|bar| bar.get("root").is_some());
    wait_for("the bar of HEADLESS-2", || try_surfaces(&socket).is_some_and(second));
    // The pointer maps onto the whole layout, which is two outputs wide now.
    let layout = layout_size(&sway);

    click_on(&mut pointer, boom, layout);
    sleep(Duration::from_millis(300));
    // The handler of `boom` blocks on the full pipe: the click on `a` waits behind it.
    click_on(&mut pointer, a, layout);
    sway.msg(&["output", "HEADLESS-2", "unplug"]);
    let edited = fs::read_to_string(&shell).expect("the shell is read").replace("text = \"a\"", "text = \"edited\"");
    fs::write(&shell, edited).expect("the edited shell is written");
    sleep(Duration::from_millis(300));

    std::thread::spawn(move || std::io::copy(&mut printed.by_ref(), &mut std::io::sink()));
    wait_for("the panic to undo the write, the click to run and the reload to keep the state", || {
        bar_state(&socket, "log").as_deref() == Some("a ")
            && try_inspect(&socket, &["reload.status"]).is_some_and(|status| status["generation"] == 2)
            && try_surfaces(&socket).is_some_and(|s| {
                s.get("bar-HEADLESS-2").is_none() && shows_text(&s["bar-HEADLESS-1"]["root"], "edited")
            })
    });

    let err = fs::read_to_string(base.join("kachel.err")).expect("the error log is read");
    assert!(err.contains("E0505") && err.contains("boom"), "the panic of `boom` is reported: {err}");
    drop(kachel);
    drop(sway);
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn a_panic_of_main_ends_the_run_on_sway() {
    for tool in ["sway", "grim", "timeout"] {
        if !on_path(tool) {
            eprintln!("skipped: `{tool}` is not on PATH; the Wayland test runs in the devshell (`nix develop`)");
            return;
        }
    }
    for backend in BACKENDS {
        main_panic_on(backend);
    }
}

/// A bar, then a panic in `main`: the run ends with its error, and the render thread does not keep the process (M7-04).
const MAIN_PANIC_SHELL: &str = "import \"kachel/shell\"

pub fn main()
  shell.bar({output = \"HEADLESS-1\", anchor = Top, height = 30px}, Text { text = \"x\" })
  panic(\"main\")
end
";

fn main_panic_on(backend: &str) {
    let base = std::env::temp_dir().join(format!("kachel-sway-{}-m{backend}", std::process::id()));
    let sway = Sway::start(&base.join("run"));
    let shell = base.join("main.kl");
    fs::write(&shell, MAIN_PANIC_SHELL).expect("the shell is written");
    let mut kachel = spawn_kachel(&sway, &base, backend, &shell, Stdio::null());
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = kachel.0.try_wait().expect("the run is waited for") {
            break status;
        }
        assert!(Instant::now() < deadline, "the run of a panicking main ends within 10 s");
        sleep(Duration::from_millis(100));
    };
    assert_eq!(status.code(), Some(101), "the run ends with the panic's exit code");
    let err = fs::read_to_string(base.join("kachel.err")).expect("the error log is read");
    assert!(err.contains("E0505"), "the panic is reported with its code: {err}");
    drop(kachel);
    drop(sway);
    let _ = fs::remove_dir_all(&base);
}

/// A bar with a shader box of 200 px that reads the pointer (M7-07, ADR 0079).
const POINTER_SHELL: &str = r#"import "kachel/shell"

component Bar({output})
  Row { padding = 4px,
    Box { width = 200px, height = 22px, paint = [Shader("pointer.wgsl")] },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"#;

/// The shader paints the left half of its box red and the right half blue, by the pointer (ADR 0079).
const POINTER_WGSL: &str = "fn paint(in: Input) -> vec4f {
    if in.pointer.x > 100.0 {
        return vec4f(1.0, 0.0, 0.0, 1.0);
    }
    return vec4f(0.0, 0.0, 1.0, 1.0);
}
";

/// A bar of 40 px with a `Scroll` of 40 px that holds four boxes of 30 px: its content is 120 px, so its offset is limited to 80 px.
const SCROLL_SHELL: &str = r#"import "kachel/shell"

component Bar({output})
  Scroll { width = 200px, height = 40px, paint = [Fill(#1e293bff)],
    Box { width = 200px, height = 30px, paint = [Fill(#38bdf8ff)] },
    Box { width = 200px, height = 30px, paint = [Fill(#22c55eff)] },
    Box { width = 200px, height = 30px, paint = [Fill(#f59e0bff)] },
    Box { width = 200px, height = 30px, paint = [Fill(#ef4444ff)] },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 40px}, Bar {output = o.name}) end)
end
"#;

/// The offset of the first `Scroll` of the scene `node`, depth first (ADR 0100).
fn scroll_offset(node: &Json) -> Option<f64> {
    if let Some(offset) = node["scroll"]["offset"].as_f64() {
        return Some(offset);
    }
    node["children"].as_array()?.iter().find_map(scroll_offset)
}

#[test]
fn a_wheel_scrolls_the_scroll_under_the_pointer_on_sway() {
    for tool in ["sway", "timeout"] {
        if !on_path(tool) {
            eprintln!("skipped: `{tool}` is not on PATH; the Wayland test runs in the devshell (`nix develop`)");
            return;
        }
    }
    for backend in BACKENDS {
        wheel_scrolls_on(backend);
    }
}

/// A wheel of the virtual pointer over the bar moves its `Scroll` by the pixels given, to its end of 80 px (ADR 0100).
fn wheel_scrolls_on(backend: &str) {
    let base = std::env::temp_dir().join(format!("kachel-swscroll-{}-{backend}", std::process::id()));
    let sway = Sway::start(&base.join("run"));
    let shell = base.join("main.kl");
    fs::write(&shell, SCROLL_SHELL).expect("the shell is written");
    let (socket, kachel) = run_shell(&sway, &base, backend, &shell);
    let offset = || scroll_offset(&surfaces(&socket)["bar-HEADLESS-1"]["root"]);

    let mut pointer = VirtualPointer::connect(&sway.dir, &sway.display);
    pointer.move_to(20, 20, OUTPUT_SIZE);
    sleep(Duration::from_millis(300));
    pointer.scroll_y(30.0);
    wait_for("the wheel to move the scroll by 30 px", || offset() == Some(30.0));
    pointer.scroll_y(80.0);
    wait_for("the scroll to stop at its end of 80 px", || offset() == Some(80.0));
    eprintln!("{backend}: the wheel moved the scroll to 80 px");

    drop(kachel);
    drop(sway);
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn a_pointer_move_draws_a_shader_that_reads_the_pointer_on_sway() {
    for tool in ["sway", "grim", "timeout"] {
        if !on_path(tool) {
            eprintln!("skipped: `{tool}` is not on PATH; the Wayland test runs in the devshell (`nix develop`)");
            return;
        }
    }
    for backend in BACKENDS {
        pointer_shader_on(backend);
    }
}

/// A move of the virtual pointer onto, across and off the bar draws its shader that reads the pointer once per move,
/// and the frame count rests while the pointer rests (ADR 0079).
fn pointer_shader_on(backend: &str) {
    let base = std::env::temp_dir().join(format!("kachel-swp-{}-{backend}", std::process::id()));
    let sway = Sway::start(&base.join("run"));
    let shell = base.join("main.kl");
    fs::write(&shell, POINTER_SHELL).expect("the shell is written");
    fs::write(base.join("pointer.wgsl"), POINTER_WGSL).expect("the shader is written");
    let (socket, kachel) = run_shell(&sway, &base, backend, &shell);
    let frames = || bar_frames(&surfaces(&socket), "bar-HEADLESS-1").expect("the bar has a frame count");

    let mut pointer = VirtualPointer::connect(&sway.dir, &sway.display);
    sleep(Duration::from_millis(500));
    let rest = frames();
    sleep(Duration::from_secs(1));
    assert_eq!(frames(), rest, "no frame while the pointer rests off the bar");

    for (x, y) in [(50u32, 15u32), (150, 15), (400, 400)] {
        let before = frames();
        pointer.move_to(x, y, OUTPUT_SIZE);
        wait_for("the bar to be drawn again after a pointer move", || frames() > before);
        sleep(Duration::from_millis(500));
        let settled = frames();
        sleep(Duration::from_secs(1));
        assert_eq!(frames(), settled, "no frame while the pointer rests at ({x}, {y})");
        eprintln!("{backend}: the move to ({x}, {y}) drew frames {before} -> {settled}");
    }

    drop(kachel);
    drop(sway);
    let _ = fs::remove_dir_all(&base);
}

/// The shader of `MARGIN_SHELL`: green where the content is transparent, that is the margin around the popup's box,
/// scaled by `amount` (ADR 0079).
const RING_FILE: &str = r#"struct Params {
    amount: f32,
}

// Paints green where the content is transparent: the margin around the popup's box is a green frame (ADR 0079).
fn effect(in: Input, p: Params) -> vec4f {
    let c = content(in.pos);
    return c + vec4f(0.0, 1.0, 0.0, 1.0) * (1.0 - c.a) * p.amount;
}
"#;

/// A bar at the top: `menu` opens a popup, plain, or with a ring when `mode` is on. The popup's box counts its clicks
/// in `hits`. The ring popup has no ring at rest and a ring while it starts (1.5 s) and while it leaves (3 s). `edge`
/// opens a ring popup at the right edge of the output (ADR 0083, #195).
const MARGIN_SHELL: &str = r#"import "kachel/shell"

component Bar({output})
  state mode = false
  state ring_open = false
  state plain_open = false
  state edge_open = false
  state hits = 0
  Row { gap = 6px,
    Box { width = 200px },
    Box {
      Text { text = "menu", padding = 4px, color = #ffffff, paint = [Fill(#333333)],
        on_click = fn()
          ring_open = mode
          plain_open = not mode
        end },
      if ring_open then
        Popup { placement = Below, offset = 4px,
          on_dismiss = fn() ring_open = false end,
          effect = Shader("ring.wgsl", {amount = 0.0}, {margin = 12px}),
          starting = { effect = Shader("ring.wgsl", {amount = 1.0}, {margin = 12px}) ~ Linear(1500ms) },
          exiting = { effect = Shader("ring.wgsl", {amount = 1.0}, {margin = 12px}) ~ Linear(3000ms) },
          Box { width = 80px, height = 40px, paint = [Fill(#ff00ff)],
            on_click = fn() hits = hits + 1 end },
        },
      end,
      if plain_open then
        Popup { placement = Below, offset = 4px,
          on_dismiss = fn() plain_open = false end,
          Box { width = 80px, height = 40px, paint = [Fill(#ff00ff)],
            on_click = fn() hits = hits + 1 end },
        },
      end,
    },
    Text { text = "mode", padding = 4px, color = #ffffff, paint = [Fill(#333333)],
      on_click = fn() mode = not mode end },
    Text { text = "hits {hits}", size = 16px },
    Box { width = 400px },
    Box {
      Text { text = "edge", padding = 4px, color = #ffffff, paint = [Fill(#333333)],
        on_click = fn() edge_open = true end },
      if edge_open then
        Popup { placement = Below, offset = 4px, align = Start,
          on_dismiss = fn() edge_open = false end,
          effect = Shader("ring.wgsl", {amount = 1.0}, {margin = 12px}),
          Box { width = 80px, height = 40px, paint = [Fill(#ff00ff)] },
        },
      end,
    },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"#;

#[test]
fn a_popup_with_a_margin_on_sway() {
    for tool in ["sway", "grim", "timeout"] {
        if !on_path(tool) {
            eprintln!("skipped: `{tool}` is not on PATH; the Wayland test runs in the devshell (`nix develop`)");
            return;
        }
    }
    for backend in BACKENDS {
        margin_popup_on(backend);
    }
}

/// The centre, in output coordinates, of the first node of `bar-HEADLESS-1` whose text is `text`.
fn text_centre(socket: &Path, text: &str) -> (u32, u32) {
    fn find<'j>(node: &'j Json, text: &str) -> Option<&'j Json> {
        if node["props"]["text"].as_str() == Some(text) {
            return Some(node);
        }
        node["children"].as_array()?.iter().find_map(|child| find(child, text))
    }
    let tree = surfaces(socket);
    let node = find(&tree["bar-HEADLESS-1"]["root"], text).expect("the bar has the text");
    let x = node["bounds"]["x"].as_f64().expect("x") + node["bounds"]["w"].as_f64().expect("w") / 2.0;
    let y = node["bounds"]["y"].as_f64().expect("y") + node["bounds"]["h"].as_f64().expect("h") / 2.0;
    (x as u32, y as u32)
}

/// The `hits` state of the bar of `MARGIN_SHELL`; None while the inspector cannot answer.
fn bar_hits(socket: &Path) -> Option<i64> {
    try_inspect(socket, &["state.get", "path=Bar"])?["state"]["hits"].as_i64()
}

/// Whether a pixel is the ring of `RING_FILE` (green over the desktop or the bar): clearly more green than blue.
fn is_ring(pixel: [u8; 3]) -> bool {
    i32::from(pixel[1]) - i32::from(pixel[2]) > 40
}

/// Whether the screenshot `file` has the ring at the left, right, top and bottom of the box `boxed`, 6 px out (the
/// margin is 12 px), in that order.
fn ring_sides(sway: &Sway, file: &Path, boxed: (usize, usize, usize, usize)) -> [bool; 4] {
    sway.grim("HEADLESS-1", "ppm", file);
    let bytes = fs::read(file).expect("the screenshot is read");
    let (width, _, data) = read_ppm(&bytes);
    let (x0, y0, x1, y1) = boxed;
    let (mid_x, mid_y) = ((x0 + x1) / 2, (y0 + y1) / 2);
    [(x0 - 6, mid_y), (x1 + 6, mid_y), (mid_x, y0 - 6), (mid_x, y1 + 6)].map(|(x, y)| is_ring(pixel(data, width, x, y)))
}

/// The popups of `MARGIN_SHELL` on `backend` (ADR 0083, #195). A popup with a margin keeps the place of its content and
/// its output pixels; the ring shows on all four sides while it starts and not at rest; a press on the content runs its
/// handler and keeps the popup; a press in the margin dismisses it, over the desktop and over the bar; a popup at the
/// right edge has its whole content on the output; and the ring shows while the popup leaves.
fn margin_popup_on(backend: &str) {
    let base = std::env::temp_dir().join(format!("kachel-sway-{}-m{backend}", std::process::id()));
    let sway = Sway::start(&base.join("run"));
    let shell = base.join("main.kl");
    fs::write(&shell, MARGIN_SHELL).expect("the shell is written");
    fs::write(base.join("ring.wgsl"), RING_FILE).expect("the shader is written");
    let (socket, kachel) = run_shell(&sway, &base, backend, &shell);
    let shot = base.join("margin.ppm");
    let menu = text_centre(&socket, "menu");
    let mode = text_centre(&socket, "mode");
    let edge = text_centre(&socket, "edge");
    let mut pointer = VirtualPointer::connect(&sway.dir, &sway.display);

    // The plain popup (no effect): no margin, and its box is the reference.
    click_at(&mut pointer, menu);
    wait_for("the plain popup to map", || try_surfaces(&socket).is_some_and(|s| s.get("popup-1").is_some()));
    let plain = surfaces(&socket)["popup-1"].clone();
    assert!(plain["margin"].is_null(), "a popup without an effect has no margin");
    let mut plain_box = None;
    wait_for("the plain popup to be drawn", || {
        plain_box = magenta_box(&sway, &shot);
        plain_box.is_some()
    });
    let plain_box = plain_box.expect("the plain popup is drawn");
    assert_eq!((plain_box.2 - plain_box.0 + 1, plain_box.3 - plain_box.1 + 1), (80, 40), "the popup is 80 by 40 px");
    click_at(&mut pointer, (400, 300));
    wait_for("the plain popup to close", || try_surfaces(&socket).is_some_and(|s| s.get("popup-1").is_none()));

    // The ring popup: a margin of 12 px, the content at the same place and on the same output pixels.
    click_at(&mut pointer, mode);
    click_at(&mut pointer, menu);
    wait_for("the ring popup to map", || try_surfaces(&socket).is_some_and(|s| s.get("popup-2").is_some()));
    let ringed = surfaces(&socket)["popup-2"].clone();
    assert_eq!(ringed["margin"].as_f64(), Some(12.0), "the surface has the margin of its effect");
    assert_eq!(ringed["position"], plain["position"], "the content is at the place it has without a margin");
    let mut ring_box = None;
    wait_for("the ring popup to be drawn", || {
        ring_box = magenta_box(&sway, &shot);
        ring_box.is_some()
    });
    let ring_box = ring_box.expect("the ring popup is drawn");
    assert_eq!(ring_box, plain_box, "the content is on the same output pixels with and without the margin");
    // While it starts the ring is on all four sides; at rest (after the 1.5 s glide) there is none.
    let mut sides = [false; 4];
    wait_for("the ring on all four sides while the popup starts", || {
        sides = ring_sides(&sway, &shot, ring_box);
        sides.iter().all(|side| *side)
    });
    eprintln!("{backend}: the ring is on the four sides of the box {ring_box:?}");
    sleep(Duration::from_millis(2500));
    assert_eq!(ring_sides(&sway, &shot, ring_box), [false; 4], "the ring is gone at rest");

    // A press on the content runs its handler and keeps the popup.
    let centre = ((ring_box.0 + ring_box.2) / 2, (ring_box.1 + ring_box.3) / 2);
    click_at(&mut pointer, (centre.0 as u32, centre.1 as u32));
    wait_for("the press on the content to count", || bar_hits(&socket) == Some(1));
    assert!(surfaces(&socket).get("popup-2").is_some(), "a press on the content keeps the popup open");

    // A press in the margin over the desktop dismisses it, and no handler of the popup runs.
    click_at(&mut pointer, (ring_box.2 as u32 + 6, centre.1 as u32));
    wait_for("the popup to close on a press in its margin over the desktop", || {
        try_surfaces(&socket).is_some_and(|s| s.get("popup-2").is_none())
    });
    assert_eq!(bar_hits(&socket), Some(1), "the press in the margin did not reach the content");

    // A press in the margin over the bar dismisses it too.
    click_at(&mut pointer, menu);
    wait_for("the ring popup to map again", || try_surfaces(&socket).is_some_and(|s| s.get("popup-3").is_some()));
    let mut again = None;
    wait_for("the ring popup to be drawn again", || {
        again = magenta_box(&sway, &shot);
        again.is_some()
    });
    let again = again.expect("the ring popup is drawn");
    click_at(&mut pointer, (((again.0 + again.2) / 2) as u32, again.1 as u32 - 6));
    wait_for("the popup to close on a press in its margin over the bar", || {
        try_surfaces(&socket).is_some_and(|s| s.get("popup-3").is_none())
    });

    // A popup at the right edge: its content is wholly on the output (the placement slides it in).
    click_at(&mut pointer, edge);
    wait_for("the edge popup to map", || try_surfaces(&socket).is_some_and(|s| s.get("popup-4").is_some()));
    let mut edge_box = None;
    wait_for("the edge popup to be drawn", || {
        edge_box = magenta_box(&sway, &shot);
        edge_box.is_some()
    });
    let edge_box = edge_box.expect("the edge popup is drawn");
    assert_eq!(edge_box.2 - edge_box.0 + 1, 80, "the whole width of the content is on the output");
    assert!(edge_box.2 < 800, "the content does not leave the output on the right: x1 is {}", edge_box.2);
    click_at(&mut pointer, (400, 300));
    wait_for("the edge popup to close", || try_surfaces(&socket).is_some_and(|s| s.get("popup-4").is_none()));

    // Leaving: the ring popup dismissed over the desktop shows its ring while it leaves (3 s glide to the ring).
    click_at(&mut pointer, menu);
    wait_for("the ring popup to map for leaving", || try_surfaces(&socket).is_some_and(|s| s.get("popup-5").is_some()));
    let mut leaving = None;
    wait_for("the ring popup to be drawn for leaving", || {
        leaving = magenta_box(&sway, &shot);
        leaving.is_some()
    });
    let leaving = leaving.expect("the ring popup is drawn");
    click_at(&mut pointer, (leaving.2 as u32 + 6, ((leaving.1 + leaving.3) / 2) as u32));
    wait_for("the ring while the popup leaves", || ring_sides(&sway, &shot, leaving).iter().any(|side| *side));
    wait_for("the leaving popup to be gone", || try_surfaces(&socket).is_some_and(|s| s.get("popup-5").is_none()));

    drop(kachel);
    drop(sway);
    let _ = fs::remove_dir_all(&base);
}

/// A blue background on each output, and a bar of a translucent black fill with a magenta panel at its top right: the
/// bar shows the blue below it (ADR 0091).
const BACKGROUND_SHELL: &str = "import \"kachel/shell\"

component Back({output})
  Column { paint = [Fill(#0000ff)] }
end

component Bar({output})
  Row { paint = [Fill(#00000080)], gap = 6px,
    Text { text = \"{output}\", size = 16px },
    Panel { position = TopRight, margin = 8px, width = 100px, height = 50px, paint = [Fill(#ff00ff)] },
  }
end

pub fn main()
  shell.each_output(fn(o)
    shell.background({output = o.name}, Back {output = o.name})
    shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name})
  end)
end
";

#[test]
fn a_background_is_a_layer_below_the_bar_on_sway() {
    for tool in ["sway", "grim", "timeout"] {
        if !on_path(tool) {
            eprintln!("skipped: `{tool}` is not on PATH; the Wayland test runs in the devshell (`nix develop`)");
            return;
        }
    }
    for backend in BACKENDS {
        background_on(backend);
    }
}

/// `kachel run` of `shell` as `spawn_kachel` runs it, with WAYLAND_DEBUG=1: the requests of the client are in its
/// stderr log (`base`/kachel.err). Sway 1.12 lists no layer surfaces, so the layer, the namespace and the zone are read
/// from there.
fn spawn_debug_kachel(sway: &Sway, base: &Path, backend: &str, shell: &Path) -> Process {
    let mut command = Command::new(KACHEL);
    command
        .arg("run")
        .arg(flag(backend))
        .arg("--inspect-socket")
        .arg(base.join("inspect.sock"))
        .arg(shell)
        .env("XDG_RUNTIME_DIR", &sway.dir)
        .env("WAYLAND_DISPLAY", &sway.display)
        .env_remove("NIRI_SOCKET")
        .env("WAYLAND_DEBUG", "1")
        .env("VK_ICD_FILENAMES", lavapipe_icd());
    Process(
        command
            .stdout(Stdio::null())
            .stderr(fs::File::create(base.join("kachel.err")).expect("the stderr log is created"))
            .spawn()
            .expect("kachel runs"),
    )
}

/// The background of `BACKGROUND_SHELL` on `backend`: it is on the layer Background with the namespace
/// `kachel-background`, it covers HEADLESS-1 and the bar keeps its place at the top; the bar's translucent fill shows
/// the blue; the workspace keeps the whole output; a change of the output's scale is followed; and an idle background
/// draws no frame (ADR 0091).
fn background_on(backend: &str) {
    let base = std::env::temp_dir().join(format!("kachel-sway-{}-b{backend}", std::process::id()));
    let sway = Sway::start(&base.join("run"));
    let shell = base.join("main.kl");
    fs::write(&shell, BACKGROUND_SHELL).expect("the shell is written");
    let socket = base.join("inspect.sock");
    // The desktop colour is a surface of the layer Background too (swaybg), and the one that comes last is on top.
    let shot = base.join("background.ppm");
    wait_for("the desktop to be drawn", || {
        sway.grim("HEADLESS-1", "ppm", &shot);
        let bytes = fs::read(&shot).expect("the screenshot is read");
        let (width, _, data) = read_ppm(&bytes);
        pixel(data, width, 400, 300) == DESKTOP
    });
    let kachel = spawn_debug_kachel(&sway, &base, backend, &shell);
    wait_for("the background and the bar of HEADLESS-1 to be drawn", || {
        try_surfaces(&socket).is_some_and(|s| {
            s.get("background-HEADLESS-1").is_some_and(|b| b.get("root").is_some())
                && s.get("bar-HEADLESS-1").is_some_and(|b| b.get("root").is_some())
        })
    });
    // The blue is drawn below the transparent part of the bar, so a pixel of the bar's free space is a mix (not black).
    wait_for("the background to be drawn", || {
        sway.grim("HEADLESS-1", "ppm", &shot);
        let bytes = fs::read(&shot).expect("the screenshot is read");
        let (width, _, data) = read_ppm(&bytes);
        pixel(data, width, 400, 300) == [0, 0, 255]
    });
    sway.grim("HEADLESS-1", "ppm", &shot);
    let bytes = fs::read(&shot).expect("the screenshot is read");
    let (width, _, data) = read_ppm(&bytes);
    let bar = pixel(data, width, 400, 5);
    eprintln!("{backend}: the bar's free pixel is {bar:?}");
    assert!(
        bar[0] <= 2 && bar[1] <= 2 && (120..=135).contains(&bar[2]),
        "the bar's translucent fill shows the blue: {bar:?}"
    );

    // The layer request: the namespace `kachel-background`, the layer 0 (Background), an exclusive zone of -1 (it
    // reserves nothing, and the bars do not push it aside) and no keyboard (0).
    let log = fs::read_to_string(base.join("kachel.err")).expect("the log is read");
    let request = log
        .lines()
        .find(|line| line.contains("get_layer_surface") && line.contains("\"kachel-background\""))
        .expect("the background asks for a layer surface with its namespace");
    let layer = request.split(", \"kachel-background\")").next().expect("the arguments").rsplit(", ").next();
    assert_eq!(layer, Some("0"), "the background is on the layer Background: {request}");
    assert!(log.contains("set_exclusive_zone(-1)"), "the background reserves no space");
    assert!(log.contains("set_keyboard_interactivity(0)"), "the background takes no keyboard");

    // Windows and bars keep their place: the workspace is the whole output, and the panel of the bar is where it is
    // without a background (8 px in from the right edge, 8 px below the bar).
    assert_eq!(workspace_rect(&sway)["width"], 800, "the workspace keeps the whole output");
    assert_eq!(
        surfaces(&socket)["panel-1"]["position"],
        serde_json::json!({"x": 692.0, "y": 38.0}),
        "the panel keeps its place"
    );
    assert_eq!(surfaces(&socket)["background-HEADLESS-1"]["size"], serde_json::json!({"w": 800, "h": 600}));

    // A change of the output's scale is followed: the background and the bar take the new logical size.
    sway.msg(&["output", "HEADLESS-1", "scale", "2"]);
    wait_for("the background to follow the scale", || {
        try_surfaces(&socket).is_some_and(|s| {
            s["background-HEADLESS-1"]["size"] == serde_json::json!({"w": 400, "h": 300})
                && s["background-HEADLESS-1"]["scale"] == 2.0
        })
    });
    assert_eq!(
        surfaces(&socket)["bar-HEADLESS-1"]["size"],
        serde_json::json!({"w": 400, "h": 30}),
        "the bar follows the scale"
    );
    // The open panel does too, though its logical size stays (#244): 8 px in from the right edge, 38 px down, 100 by 50,
    // each twice as many pixels.
    let mut shown = None;
    let deadline = Instant::now() + Duration::from_secs(5);
    while shown != Some((584, 76, 783, 175)) && Instant::now() < deadline {
        sleep(Duration::from_millis(100));
        shown = magenta_box(&sway, &shot);
    }
    assert_eq!(shown, Some((584, 76, 783, 175)), "the open panel is drawn at the new scale");

    // Idle: a second without a change draws no frame of the background.
    sleep(Duration::from_millis(500));
    let before = surfaces(&socket)["background-HEADLESS-1"]["frames"].clone();
    sleep(Duration::from_millis(1000));
    assert_eq!(surfaces(&socket)["background-HEADLESS-1"]["frames"], before, "an idle background draws no frame");

    drop(kachel);
    drop(sway);
    let _ = fs::remove_dir_all(&base);
}

/// A bar with a button that opens a window (ADR 0099). The window is magenta, 200 by 100 px at first and at least 120 by 60. Its
/// text shows the last key; the key `r` renames it. A click on `menu` opens a popup below it. The first request to close is
/// refused, the second closes it.
const WINDOW_SHELL: &str = r##"import "kachel/shell"

component Bar({output})
  state open = false
  state menu = false
  state asked = 0
  state last = "none"
  state title = "First"
  Row { height = 30px, paint = [Fill(#000000)],
    Text { text = "open", on_click = fn() open = true end, padding = 4px, color = #ffffff, paint = [Fill(#333333)] },
    if open then
      Window { title = title, app_id = "kachel.test", width = 200px, height = 100px, min_width = 120px, min_height = 60px,
        paint = [Fill(#ff00ff)],
        on_close = fn()
          asked = asked + 1
          if asked == 2 then open = false end
        end,
        on_key = fn(k)
          last = k.name
          if k.name == "r" then title = "Second" end
          true
        end,
        Box { width = 60px, height = 20px, paint = [Fill(#000000)], on_click = fn() menu = true end,
          if menu then
            Popup { placement = Below, on_dismiss = fn() menu = false end,
              Box { width = 40px, height = 20px, paint = [Fill(#00ff00)] },
            },
          end,
        },
      },
    end,
  }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {output = "HEADLESS-1"})
end
"##;

#[test]
fn a_window_is_sized_closed_and_focused_by_sway() {
    for tool in ["sway", "grim", "timeout", "wtype"] {
        if !on_path(tool) {
            eprintln!("skipped: `{tool}` is not on PATH; the Wayland test runs in the devshell (`nix develop`)");
            return;
        }
    }
    for backend in BACKENDS {
        window_on(backend);
    }
}

/// The window of the app id `kachel.test` in the tree of `sway`; None when there is none.
fn sway_window(sway: &Sway) -> Option<Json> {
    fn find(node: &Json) -> Option<Json> {
        if node["app_id"] == "kachel.test" {
            return Some(node.clone());
        }
        let below = ["nodes", "floating_nodes"].into_iter().filter_map(|key| node[key].as_array()).flatten();
        below.into_iter().find_map(find)
    }
    find(&serde_json::from_str(&sway.msg(&["-t", "get_tree"])).expect("sway gives its tree"))
}

/// The size of the content of the window in the tree of `sway`.
fn sway_size(sway: &Sway) -> Option<(i64, i64)> {
    let rect = sway_window(sway)?["window_rect"].clone();
    Some((rect["width"].as_i64()?, rect["height"].as_i64()?))
}

/// The size of the surface `name` in the scene.
fn scene_size(socket: &Path, name: &str) -> Option<(i64, i64)> {
    let size = try_surfaces(socket)?.get(name)?["size"].clone();
    Some((size["w"].as_f64()? as i64, size["h"].as_f64()? as i64))
}

/// The size in pixels of a screenshot of the surface `name`: its logical size times the scale it is drawn at.
fn drawn_size(socket: &Path, file: &Path, name: &str) -> Option<(u32, u32)> {
    let status = Command::new(KACHEL)
        .args(["inspect", "--socket"])
        .arg(socket)
        .args(["screenshot", &format!("surface={name}"), "--out"])
        .arg(file)
        .stdout(Stdio::null())
        .status()
        .expect("kachel inspect runs");
    let bytes = status.success().then(|| fs::read(file).ok())??;
    let side = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().expect("four bytes"));
    Some((side(16), side(20)))
}

/// The window of `WINDOW_SHELL` on `backend`: sway tiles it over the workspace, floats it, resizes it, moves it to an output of
/// another scale, focuses it for the keys, and asks it to close, which the program refuses once.
fn window_on(backend: &str) {
    let base = std::env::temp_dir().join(format!("kachel-sway-{}-w{backend}", std::process::id()));
    let sway = Sway::start(&base.join("run"));
    let shell = base.join("main.kl");
    fs::write(&shell, WINDOW_SHELL).expect("the shell is written");
    let kachel = spawn_debug_kachel(&sway, &base, backend, &shell);
    let socket = base.join("inspect.sock");
    wait_for("the bar of HEADLESS-1 to be drawn", || {
        try_surfaces(&socket).is_some_and(|s| s.get("bar-HEADLESS-1").is_some_and(|bar| bar.get("root").is_some()))
    });
    let shot = base.join("window.ppm");
    let mut pointer = VirtualPointer::connect(&sway.dir, &sway.display);

    // Tiled: sway gives the size, and the content fills it. The title and the app id are those of the element.
    click_at(&mut pointer, bar_button_centre(&socket, 0));
    wait_for("the window to map", || sway_window(&sway).is_some());
    let shown = sway_window(&sway).expect("the window is mapped");
    assert_eq!(shown["name"], "First", "sway shows the title");
    wait_for("the window to be laid out in its tile", || {
        sway_size(&sway).is_some_and(|size| size.0 > 600 && scene_size(&socket, "window-1") == Some(size))
    });
    wait_for("the window to be drawn in its tile", || {
        magenta_box(&sway, &shot)
            .is_some_and(|(x0, _, x1, _)| Some((x1 - x0 + 1) as i64) == sway_size(&sway).map(|s| s.0))
    });

    // Floating: the size is left to the window, which takes its first one.
    sway.msg(&["[app_id=kachel.test] floating enable"]);
    wait_for("the window to float at its first size", || scene_size(&socket, "window-1") == Some((200, 100)));
    // A resize by the user, and one below the smallest size. sway counts its border and title bar in, so the content is less.
    sway.msg(&["[app_id=kachel.test] resize set 300 200"]);
    wait_for("the content to follow the resize", || {
        let size = scene_size(&socket, "window-1");
        size.is_some_and(|size| (280..=300).contains(&size.0)) && size == sway_size(&sway)
    });
    // sway's own command goes below the smallest size: the content is laid out in what it gives all the same.
    sway.msg(&["[app_id=kachel.test] resize set 80 60"]);
    wait_for("the content to follow a size below the smallest one", || {
        let size = scene_size(&socket, "window-1");
        size.is_some_and(|size| size.0 < 120) && size == sway_size(&sway)
    });
    sway.msg(&["[app_id=kachel.test] resize set 300 200"]);
    wait_for("the window to be large again", || scene_size(&socket, "window-1").is_some_and(|size| size.0 > 200));

    // The keys come with the focus; the title follows the state.
    sway.msg(&["[app_id=kachel.test] focus"]);
    type_keys(&sway, &["r"]);
    wait_for("the window to get r", || bar_state(&socket, "last").as_deref() == Some("r"));
    wait_for("sway to show the new title", || sway_window(&sway).is_some_and(|w| w["name"] == "Second"));

    // A popup opens below its element in the window, and a press on the desktop dismisses it.
    let rect = |key: &str, side: &str| sway_window(&sway).expect("the window")[key][side].as_u64().expect("a number");
    let content = (rect("rect", "x") + rect("window_rect", "x"), rect("rect", "y") + rect("window_rect", "y"));
    click_at(&mut pointer, (content.0 as u32 + 10, content.1 as u32 + 10));
    wait_for("the popup of the window", || try_surfaces(&socket).is_some_and(|s| s.get("popup-1").is_some()));
    assert_eq!(surfaces(&socket)["popup-1"]["parent"], "window-1", "the popup is one of the window");
    // Centred below the 60 by 20 px element at the corner of the window: x (60 - 40) / 2, y 20.
    wait_for("the popup to be placed", || {
        try_surfaces(&socket).is_some_and(|s| s["popup-1"]["position"] == serde_json::json!({"x": 10.0, "y": 20.0}))
    });
    click_at(&mut pointer, (780, 580));
    wait_for("the popup to be dismissed", || bar_flag(&socket, "menu") == Some(false));

    // On an output of scale 2 the window is drawn at that scale, and at scale 1 again on the way back.
    let png = base.join("window.png");
    let size = scene_size(&socket, "window-1").expect("the window is open");
    let times = |scale: i64| Some(((size.0 * scale) as u32, (size.1 * scale) as u32));
    assert_eq!(drawn_size(&socket, &png, "window-1"), times(1), "the window is drawn at scale 1");
    sway.msg(&["create_output"]);
    sway.msg(&["output HEADLESS-2 scale 1.5"]);
    sway.msg(&["[app_id=kachel.test] move to output HEADLESS-2"]);
    wait_for("the window to be drawn at the next whole scale", || drawn_size(&socket, &png, "window-1") == times(2));
    sway.msg(&["[app_id=kachel.test] move to output HEADLESS-1"]);
    wait_for("the window to be drawn at scale 1 again", || drawn_size(&socket, &png, "window-1") == times(1));

    // The first request to close is refused: the window stays. The second one closes it.
    sway.msg(&["[app_id=kachel.test] kill"]);
    wait_for("the window to be asked", || {
        try_inspect(&socket, &["state.get", "path=Bar"]).is_some_and(|s| s["state"]["asked"] == 1)
    });
    sleep(Duration::from_millis(300));
    assert!(sway_window(&sway).is_some(), "a refused close keeps the window");
    sway.msg(&["[app_id=kachel.test] kill"]);
    wait_for("the window to close", || sway_window(&sway).is_none());
    assert!(surfaces(&socket).get("window-1").is_none(), "the window is not in the scene any more");
    assert!(surfaces(&socket).get("bar-HEADLESS-1").is_some(), "the bar stays");
    let errors = fs::read_to_string(base.join("kachel.err")).expect("the stderr log is read");
    assert!(!errors.contains("error["), "no error was reported");
    // What sway's tree does not show is in the requests: the smallest size, and that the decorations are asked of sway.
    assert!(errors.contains(".set_min_size(120, 60)"), "the smallest size is sent");
    assert!(errors.contains("zxdg_toplevel_decoration_v1") && errors.contains(".set_mode(2)"), "sway is to decorate");

    drop(kachel);
    drop(sway);
    let _ = fs::remove_dir_all(&base);
}

/// A bar per output, and a magenta window of `shell.window` (ADR 0099) that a package state holds open. `{TITLE}` is its title.
const SHELL_WINDOW_SHELL: &str = r##"import "kachel/shell"

state open = true

component Bar({output})
  Row { height = 30px, paint = [Fill(#000000)], Text { text = output } }
end

component Windows()
  state typed = ""
  Column {
    if open then
      Window { title = "{TITLE}", app_id = "kachel.test", width = 200px, height = 100px, paint = [Fill(#ff00ff)],
        on_close = fn() open = false end,
        on_key = fn(k)
          typed = typed .. k.name
          true
        end,
      },
    end,
  }
end

pub fn main()
  shell.window(Windows {})
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"##;

#[test]
fn a_window_of_the_shell_outlives_its_output_and_a_reload_on_sway() {
    for tool in ["sway", "grim", "timeout", "wtype"] {
        if !on_path(tool) {
            eprintln!("skipped: `{tool}` is not on PATH; the Wayland test runs in the devshell (`nix develop`)");
            return;
        }
    }
    for backend in BACKENDS {
        shell_window_on(backend);
    }
}

/// The window of `SHELL_WINDOW_SHELL` on `backend`: a hot reload keeps the window of sway with its size, its keyboard focus and its
/// state; and it stays when the outputs go, the last one included.
fn shell_window_on(backend: &str) {
    let base = std::env::temp_dir().join(format!("kachel-sway-{}-s{backend}", std::process::id()));
    let sway = Sway::start(&base.join("run"));
    let shell = base.join("main.kl");
    fs::write(&shell, SHELL_WINDOW_SHELL.replace("{TITLE}", "one")).expect("the shell is written");
    let (socket, kachel) = run_shell(&sway, &base, backend, &shell);
    let shot = base.join("window.ppm");
    wait_for("the window to map", || sway_window(&sway).is_some_and(|w| w["name"] == "one"));
    let id = sway_window(&sway).expect("the window")["id"].clone();
    let typed = |keys: &str| {
        try_inspect(&socket, &["state.get", "path=Windows"]).is_some_and(|answer| answer["state"]["typed"] == keys)
    };
    sway.msg(&["[app_id=kachel.test] floating enable, resize set 400 300, focus"]);
    wait_for("the window to have its new size", || scene_size(&socket, "window-1").is_some_and(|size| size.0 > 300));
    let size = scene_size(&socket, "window-1");
    type_keys(&sway, &["a"]);
    wait_for("the window to get a", || typed("a"));

    // A hot reload: the same window of sway has the new title, and the keys still go to it.
    fs::write(&shell, SHELL_WINDOW_SHELL.replace("{TITLE}", "two")).expect("the edit is written");
    wait_for("sway to show the new title", || sway_window(&sway).is_some_and(|w| w["name"] == "two"));
    assert_eq!(sway_window(&sway).expect("the window")["id"], id, "the reload keeps the window");
    wait_for("the window after the reload", || scene_size(&socket, "window-1") == size);
    type_keys(&sway, &["b"]);
    wait_for("the window to get b, with its state kept", || typed("ab"));

    // The output the window is on goes, then the last one: the bars close, and the window stays.
    sway.msg(&["create_output"]);
    wait_for("the bar of the new output", || {
        try_surfaces(&socket).is_some_and(|s| s.get("bar-HEADLESS-2").is_some_and(|bar| bar.get("root").is_some()))
    });
    sway.msg(&["[app_id=kachel.test] move to output HEADLESS-2"]);
    for (name, bar) in [("HEADLESS-2", "bar-HEADLESS-2"), ("HEADLESS-1", "bar-HEADLESS-1")] {
        sway.msg(&["output", name, "unplug"]);
        wait_for("the bar to close with its output", || try_surfaces(&socket).is_some_and(|s| s.get(bar).is_none()));
        assert!(surfaces(&socket).get("window-1").is_some(), "the window stays when {name} goes");
    }

    // A new output shows the same window again, and it draws.
    sway.msg(&["create_output"]);
    wait_for("the bar of the next output", || {
        try_surfaces(&socket).is_some_and(|s| s.get("bar-HEADLESS-3").is_some_and(|bar| bar.get("root").is_some()))
    });
    assert_eq!(sway_window(&sway).expect("the window is still there")["id"], id, "it is the same window");
    wait_for("the window to be drawn on the new output", || {
        sway.grim("HEADLESS-3", "ppm", &shot);
        let bytes = fs::read(&shot).expect("the screenshot is read");
        let (width, height, data) = read_ppm(&bytes);
        (0..height).any(|y| (0..width).any(|x| pixel(data, width, x, y) == MAGENTA))
    });
    sway.msg(&["[app_id=kachel.test] kill"]);
    wait_for("the window to close", || sway_window(&sway).is_none());

    drop(kachel);
    drop(sway);
    let _ = fs::remove_dir_all(&base);
}

/// A window with two stops, `one` and `two`: a Tab moves the focus from one to the other, and an `a` goes to the focused one. `one`
/// records every `a` it gets in `held`, so a held key shows its repeats (#251).
const TAB_SHELL: &str = r##"import "kachel/shell"

component Bar({output})
  state open = false
  state seen = "none"
  state held = ""
  Row { height = 30px, paint = [Fill(#000000)],
    Text { text = "open", on_click = fn() open = true end, padding = 4px, color = #ffffff, paint = [Fill(#333333)] },
    if open then
      Window { title = "Focus", app_id = "kachel.test", width = 200px, height = 100px, on_close = fn() open = false end,
        Column {
          Text { id = "one", text = "one", padding = 4px, on_click = fn() seen = "click" end,
            on_key = fn(k)
              if k.name == "a" then
                seen = "one"
                held = held .. "x"
                true
              else
                false
              end
            end },
          Text { id = "two", text = "two", padding = 4px, on_click = fn() seen = "click" end,
            on_key = fn(k)
              if k.name == "a" then
                seen = "two"
                true
              else
                false
              end
            end },
        },
      }
    end,
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {output = o.name}) end)
end
"##;

#[test]
fn a_tab_moves_the_focus_in_a_window_and_a_held_key_repeats_on_sway() {
    for tool in ["sway", "grim", "timeout", "wtype"] {
        if !on_path(tool) {
            eprintln!("skipped: `{tool}` is not on PATH; the Wayland test runs in the devshell (`nix develop`)");
            return;
        }
    }
    for backend in BACKENDS {
        tab_on(backend);
    }
}

fn tab_on(backend: &str) {
    let base = std::env::temp_dir().join(format!("kachel-sway-{}-t{backend}", std::process::id()));
    // The keyboard of the test repeats at a rate that is quick enough to count (#251).
    let sway = Sway::start_with(&base.join("run"), "input * repeat_rate 25\ninput * repeat_delay 300\n");
    let shell = base.join("main.kl");
    fs::write(&shell, TAB_SHELL).expect("the shell is written");
    let _kachel = spawn_debug_kachel(&sway, &base, backend, &shell);
    let socket = base.join("inspect.sock");
    wait_for("the bar of HEADLESS-1 to be drawn", || {
        try_surfaces(&socket).is_some_and(|s| s.get("bar-HEADLESS-1").is_some_and(|bar| bar.get("root").is_some()))
    });
    let mut pointer = VirtualPointer::connect(&sway.dir, &sway.display);
    click_at(&mut pointer, bar_button_centre(&socket, 0));
    wait_for("the window to map", || sway_window(&sway).is_some());
    sway.msg(&["[app_id=kachel.test] focus"]);

    // The first Tab focuses `one`, which takes the `a`.
    type_keys(&sway, &["-k", "Tab"]);
    type_keys(&sway, &["a"]);
    wait_for("the Tab to focus `one`, which takes the a", || bar_state(&socket, "seen").as_deref() == Some("one"));

    // A held `a` repeats: `one` gets it again and again, and nothing more after the release.
    let before = bar_state(&socket, "held").unwrap_or_default();
    type_keys(&sway, &["-P", "a", "-s", "1200", "-p", "a"]);
    wait_for("the held a to reach `one` at least three times", || {
        bar_state(&socket, "held").is_some_and(|held| held.len() >= before.len() + 4)
    });
    let released = bar_state(&socket, "held").unwrap_or_default();
    sleep(Duration::from_millis(300));
    assert_eq!(bar_state(&socket, "held").unwrap_or_default(), released, "no key comes after the release");

    // The second Tab focuses `two`.
    type_keys(&sway, &["-k", "Tab"]);
    type_keys(&sway, &["a"]);
    wait_for("the second Tab to focus `two`, which takes the a", || {
        bar_state(&socket, "seen").as_deref() == Some("two")
    });
}
