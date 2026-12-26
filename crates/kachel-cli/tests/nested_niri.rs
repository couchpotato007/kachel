//! The shell on a nested niri (ADR 0032 amendment, #260). `scripts/nested-niri.sh` starts niri inside a headless sway,
//! with its own session bus; these tests run `examples/bar` on it and check the bar, a click, the keyboard and the end
//! of the setup. They are skipped with a printed reason when a tool of the setup is not on PATH, as the sway tests are.
//! The tests run one at a time, since each has a compositor pair. Every wait has a timeout, and the setup is ended when
//! a test fails.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Mutex;
use std::thread::sleep;
use std::time::{Duration, Instant};

mod common;

use common::wayland::{pixel, read_ppm, surfaces, try_surfaces, wait_for, Process, Toplevels, VirtualPointer, KACHEL};
use common::{flag, lavapipe_icd};
use serde_json::Value as Json;

/// The one implementation of the setup (`scripts/nested-niri.sh`); the tests start it, as an agent does by hand.
const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/nested-niri.sh");

/// The sample bar, which every test copies into the setup's directory.
const BAR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/bar");

/// The size of the output of the setup (`scripts/nested-niri.sh`: one output that fills the sway output of 1280 by
/// 800).
const OUTPUT_SIZE: (u32, u32) = (1280, 800);

/// The longest the setup may take to be ready: the script's limit of 20 s for each server, and the two servers in turn.
const READY: Duration = Duration::from_secs(60);

/// The tests run one at a time.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Whether every tool of the setup is on PATH; prints the first one that is not (the test is then skipped).
fn tools_present() -> bool {
    for tool in ["sway", "grim", "timeout", "niri", "wtype", "setpriv", "dbus-daemon", "dbus-send"] {
        if !on_path(tool) {
            eprintln!("skipped: `{tool}` is not on PATH; the nested niri runs in the devshell (`nix develop`)");
            return false;
        }
    }
    true
}

/// Whether `name` is an executable on PATH.
fn on_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(name).is_file()))
}

/// A directory of the test, short enough for the sockets of the setup (a unix socket path has at most 107 bytes).
fn test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kn{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

/// Removes the directory of a test and the stderr file of its setup.
fn remove_test_dir(dir: &Path) {
    let _ = fs::remove_dir_all(dir);
    let _ = fs::remove_file(dir.with_extension("err"));
}

/// The setup of `scripts/nested-niri.sh` in `dir`, ready (its `env` file is there). Dropping it ends the setup with
/// SIGTERM, and kills it after ten seconds if it has not ended.
struct NestedNiri {
    child: Child,
    dir: PathBuf,
    env: Vec<(String, String)>,
}

impl NestedNiri {
    /// The setup in `dir`, which must be new or empty; panics when it does not start.
    fn start(dir: &Path) -> NestedNiri {
        NestedNiri::try_start(dir, None).unwrap_or_else(|why| panic!("the setup does not start: {why}"))
    }

    /// The setup in `dir`, with `config` as `NESTED_NIRI_CONFIG` when given. Err with the reason when the script ends
    /// before the setup is ready; its stderr is in the file next to `dir`, named `DIR.err`.
    fn try_start(dir: &Path, config: Option<&Path>) -> Result<NestedNiri, String> {
        let _ = fs::remove_dir_all(dir);
        fs::create_dir_all(dir).expect("the directory of the setup is created");
        let err = dir.with_extension("err");
        let mut command = Command::new("setpriv");
        command.args(["--pdeathsig", "TERM", SCRIPT]).arg(dir).env_remove("NESTED_NIRI_CONFIG").stdin(Stdio::null());
        if let Some(config) = config {
            command.env("NESTED_NIRI_CONFIG", config);
        }
        let child = command
            .stdout(Stdio::null())
            .stderr(fs::File::create(&err).expect("the stderr of the setup is created"))
            .spawn()
            .expect("the setup script starts");
        let mut setup = NestedNiri { child, dir: dir.to_path_buf(), env: Vec::new() };
        let deadline = Instant::now() + READY;
        loop {
            if let Ok(text) = fs::read_to_string(dir.join("env")) {
                setup.env = parse_env(&text);
                return Ok(setup);
            }
            if let Ok(Some(status)) = setup.child.try_wait() {
                return Err(format!("the script ended with {status}: {}", tail(&err)));
            }
            if Instant::now() >= deadline {
                return Err(format!("not ready within {READY:?}: {}", tail(&err)));
            }
            sleep(Duration::from_millis(100));
        }
    }

    /// The value of a variable of the setup's `env` file.
    fn var(&self, name: &str) -> &str {
        &self.env.iter().find(|(key, _)| key == name).unwrap_or_else(|| panic!("the setup has no {name}")).1
    }

    /// A command in the setup's environment.
    fn command(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        // The setup has no display or sway socket of its own; the ones of the caller are not used (as the script does).
        command.env_remove("DISPLAY").env_remove("SWAYSOCK");
        for (name, value) in &self.env {
            command.env(name, value);
        }
        command
    }

    /// `niri msg -j ARGS`, parsed.
    fn niri_json(&self, args: &[&str]) -> Json {
        let out = self.command("niri").args(["msg", "-j"]).args(args).output().expect("niri msg runs");
        assert!(out.status.success(), "niri msg {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).expect("niri msg prints JSON")
    }

    /// `niri msg action ARGS`.
    fn niri_action(&self, args: &[&str]) {
        let out = self.command("niri").args(["msg", "action"]).args(args).output().expect("niri msg runs");
        assert!(out.status.success(), "niri msg action {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    }

    /// The directory of the setup's runtime files (`XDG_RUNTIME_DIR`).
    fn runtime_dir(&self) -> PathBuf {
        self.dir.join("run")
    }
}

impl Drop for NestedNiri {
    fn drop(&mut self) {
        // SIGTERM: the script ends niri, sway and the bus in that order, and waits for them.
        unsafe { libc::kill(self.child.id() as libc::pid_t, libc::SIGTERM) };
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            sleep(Duration::from_millis(100));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The `export NAME='value'` lines of the `env` file of the setup.
fn parse_env(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| line.strip_prefix("export "))
        .filter_map(|line| {
            let (name, value) = line.split_once('=')?;
            Some((name.to_string(), value.trim_matches('\'').to_string()))
        })
        .collect()
}

/// The last lines of a log, for a message.
fn tail(log: &Path) -> String {
    let text = fs::read_to_string(log).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(30)..].join(" | ")
}

/// Copies the directory `from` to `to`, recursively.
fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("the copy is created");
    for entry in fs::read_dir(from).expect("the directory is read") {
        let entry = entry.expect("the entry is read");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("the type is read").is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).expect("the file is copied");
        }
    }
}

/// The first node with `id` in the JSON `value`, depth first.
fn find_id<'j>(value: &'j Json, id: &str) -> Option<&'j Json> {
    if value["id"] == id {
        return Some(value);
    }
    match value {
        Json::Object(map) => map.values().find_map(|child| find_id(child, id)),
        Json::Array(items) => items.iter().find_map(|child| find_id(child, id)),
        _ => None,
    }
}

/// The ids of all nodes of `value` that start with `prefix`, depth first.
fn ids_with(value: &Json, prefix: &str, out: &mut Vec<String>) {
    if let Some(id) = value["id"].as_str() {
        if id.starts_with(prefix) {
            out.push(id.to_string());
        }
    }
    match value {
        Json::Object(map) => map.values().for_each(|child| ids_with(child, prefix, out)),
        Json::Array(items) => items.iter().for_each(|child| ids_with(child, prefix, out)),
        _ => {}
    }
}

/// Whether two colours are the same within three per channel.
fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(x, y)| (i32::from(*x) - i32::from(y)).abs() <= 3)
}

/// The colour of the first `Fill` of the node `id` in the inspector (`props.paint`, `#rrggbbaa`), or None.
fn fill_of(tree: &Json, id: &str) -> Option<[u8; 3]> {
    let fill = find_id(tree, id)?["props"]["paint"].as_array()?.iter().find_map(|paint| paint["Fill"].as_str())?;
    let hex = fill.strip_prefix('#')?.get(..6)?;
    let rgb = u32::from_str_radix(hex, 16).ok()?;
    Some([(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8])
}

/// The bounds (x, y, w, h) of the node `id` in the inspector, in output coordinates.
fn bounds_of(tree: &Json, id: &str) -> Option<(f64, f64, f64, f64)> {
    let b = &find_id(tree, id)?["bounds"];
    Some((b["x"].as_f64()?, b["y"].as_f64()?, b["w"].as_f64()?, b["h"].as_f64()?))
}

/// Whether the screenshot of `output` shows the fill of the node `id` just inside its left edge, at its middle, and not
/// that colour at the same x 60 px down (below the bar). The screenshot is written to `shot`.
fn left_edge_shows(setup: &NestedNiri, tree: &Json, id: &str, output: &str, shot: &Path) -> bool {
    let (Some(fill), Some((x, y, _, h))) = (fill_of(tree, id), bounds_of(tree, id)) else {
        return false;
    };
    screenshot(setup, output, shot);
    let bytes = fs::read(shot).expect("the screenshot is read");
    let (width, _, data) = read_ppm(&bytes);
    let (px, py) = (x.ceil() as usize + 1, (y + h / 2.0) as usize);
    near(pixel(data, width, px, py), fill) && !near(pixel(data, width, px, 60), fill)
}

/// The centre, in output coordinates, of the node with `id` (its `bounds`, as the inspector gives them).
fn centre_of(tree: &Json, id: &str) -> Option<(u32, u32)> {
    let node = find_id(tree, id)?;
    let b = &node["bounds"];
    let x = b["x"].as_f64()? + b["w"].as_f64()? / 2.0;
    let y = b["y"].as_f64()? + b["h"].as_f64()? / 2.0;
    Some((x as u32, y as u32))
}

/// Starts `kachel run` on the bar of the setup, with its inspector socket in `app`, and waits until the bar of `output`
/// is drawn. The process ends when the returned guard is dropped.
fn run_bar(setup: &NestedNiri, app: &Path, output: &str) -> (PathBuf, Process) {
    run_program(setup, app, Path::new(BAR), output)
}

/// Like `run_bar`, for the program in the directory `source`, which is copied to `app/bar`.
fn run_program(setup: &NestedNiri, app: &Path, source: &Path, output: &str) -> (PathBuf, Process) {
    copy_dir(source, &app.join("bar"));
    let socket = app.join("inspect.sock");
    let child = setup
        .command(KACHEL)
        .arg("run")
        .arg(flag("jit"))
        .arg("--inspect-socket")
        .arg(&socket)
        .arg(app.join("bar"))
        .env("VK_ICD_FILENAMES", lavapipe_icd())
        .stdout(Stdio::null())
        .stderr(fs::File::create(app.join("kachel.err")).expect("the stderr log is created"))
        .spawn()
        .expect("kachel runs");
    let bar = format!("bar-{output}");
    wait_for("the bar to be drawn on the nested niri", || {
        try_surfaces(&socket).is_some_and(|s| s.get(&bar).is_some_and(|bar| bar.get("root").is_some()))
    });
    (socket, Process(child))
}

/// The name of the one output of the nested niri, and its logical width.
fn the_output(setup: &NestedNiri) -> String {
    let outputs = setup.niri_json(&["outputs"]);
    let (name, output) = outputs.as_object().and_then(|map| map.iter().next()).expect("niri has an output");
    assert_eq!(output["logical"]["width"], OUTPUT_SIZE.0, "the output is as wide as the sway output");
    name.clone()
}

/// The indices of the workspaces of `output` in `niri msg -j workspaces`, sorted.
fn niri_indices(setup: &NestedNiri, output: &str) -> Vec<u64> {
    let mut indices: Vec<u64> = setup
        .niri_json(&["workspaces"])
        .as_array()
        .expect("niri lists workspaces")
        .iter()
        .filter(|ws| ws["output"] == output)
        .filter_map(|ws| ws["idx"].as_u64())
        .collect();
    indices.sort();
    indices
}

/// The indices of the workspace buttons of the bar of `output` (`ws-N`), sorted.
fn bar_indices(surfaces: &Json, output: &str) -> Vec<u64> {
    let mut ids = Vec::new();
    ids_with(&surfaces[format!("bar-{output}")]["root"], "ws-", &mut ids);
    let mut indices: Vec<u64> = ids.iter().filter_map(|id| id["ws-".len()..].parse().ok()).collect();
    indices.sort();
    indices
}

/// The id of the focused workspace in niri, on `output`.
fn focused_workspace(setup: &NestedNiri, output: &str) -> Option<u64> {
    setup.niri_json(&["workspaces"]).as_array()?.iter().find(|ws| ws["output"] == output && ws["is_focused"] == true)?
        ["idx"]
        .as_u64()
}

/// Types `text` into the focused window with `wtype`, on the nested niri, as fast as `wtype` sends it.
fn type_text(setup: &NestedNiri, text: &str) {
    let out: Output = setup.command("wtype").arg(text).output().expect("wtype runs");
    assert!(out.status.success(), "wtype failed: {}", String::from_utf8_lossy(&out.stderr));
}

/// `grim` of `output` on the nested niri, as a PPM file.
fn screenshot(setup: &NestedNiri, output: &str, file: &Path) {
    let status = setup
        .command("timeout")
        .arg("10")
        .arg("grim")
        .args(["-o", output, "-t", "ppm"])
        .arg(file)
        .status()
        .expect("grim runs");
    assert!(status.success(), "grim of {output} failed");
}

/// A bar with a box that asks for an activation token when it is clicked, and a text that shows the answer: `-` before
/// the first answer, `none` when the compositor gives no token (ADR 0103, point 5 and its Details).
const TOKEN_BAR: &str = r#"import "kachel/shell"

fn show(t: Option[string]): string
  match t
    Some(s) => s
    None => "none"
  end
end

component Bar({output})
  state token = "-"
  Row { height = 60px,
    Box {
      id = "ask", width = 200px, height = 40px, padding = 8px, paint = [Fill(#334155ff)],
      on_click = fn()
        shell.activation_token(fn(t) token = show(t) end)
      end,
      Text { id = "ask-label", text = "ask" },
    },
    Text { id = "token", text = token },
  }
end

pub fn main()
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 60px}, Bar {output = o.name}) end)
end
"#;

/// The app id of the focused window in niri, if one is focused.
fn focused_app(setup: &NestedNiri) -> Option<String> {
    let windows = setup.niri_json(&["windows"]);
    windows.as_array()?.iter().find(|w| w["is_focused"] == true)?["app_id"].as_str().map(str::to_string)
}

/// The id in niri of the window with `app_id`, if niri lists it.
fn window_id(setup: &NestedNiri, app_id: &str) -> Option<u64> {
    let windows = setup.niri_json(&["windows"]);
    windows.as_array()?.iter().find(|w| w["app_id"] == app_id)?["id"].as_u64()
}

/// The text of the node `token` of the bar, which shows the last answer of the program.
fn token_text(socket: &Path) -> Option<String> {
    let tree = try_surfaces(socket)?;
    find_id(&tree, "token")?["props"]["text"].as_str().map(str::to_string)
}

/// A press and a release of the left button at the centre of the node `id` of the bar.
fn click_node(pointer: &mut VirtualPointer, socket: &Path, id: &str) {
    let at = centre_of(&surfaces(socket), id).expect("the node is on the bar");
    pointer.move_to(at.0, at.1, OUTPUT_SIZE);
    sleep(Duration::from_millis(300));
    pointer.press();
    pointer.release();
}

/// Waits until the bar shows a token that is not `before` (and not the start text), and returns it. A bar that shows
/// `none` gives no token: that fails the test.
fn wait_for_token(socket: &Path, before: Option<&str>) -> String {
    wait_for("the click to show a token", || {
        token_text(socket).is_some_and(|text| text != "-" && Some(text.as_str()) != before)
    });
    let token = token_text(socket).expect("the token is shown");
    assert_ne!(token, "none", "the compositor gave the click no token");
    token
}

/// A click on the box of the bar asks niri for an activation token, and the token brings a window of this test to the
/// front (ADR 0103, point 5 and its Details). The counter-check comes first: a made-up token focuses nothing. Then the
/// token of a click, used at once; then the token of another click, used 3 s later, which is recorded and not asserted.
#[test]
fn an_activation_token_from_a_click_brings_a_window_to_the_front() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("token");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let app = base.join("app");
    let source = base.join("source");
    fs::create_dir_all(&app).expect("the directory of the app is created");
    fs::create_dir_all(&source).expect("the directory of the program is created");
    fs::write(source.join("main.kl"), TOKEN_BAR).expect("the program is written");
    let (socket, bar) = run_program(&setup, &app, &source, &output);

    // Two windows of this test; the second one opened is the focused one.
    let mut toplevels = Toplevels::connect(&setup.runtime_dir(), setup.var("WAYLAND_DISPLAY"));
    toplevels.open("kachel.test.a");
    toplevels.open("kachel.test.b");
    wait_for("niri to list both windows, with b focused", || {
        window_id(&setup, "kachel.test.a").is_some()
            && window_id(&setup, "kachel.test.b").is_some()
            && focused_app(&setup).as_deref() == Some("kachel.test.b")
    });
    let (a, b) = (window_id(&setup, "kachel.test.a").unwrap(), window_id(&setup, "kachel.test.b").unwrap());

    // The counter-check: a made-up token focuses nothing. The round trip makes sure niri has read the request first.
    toplevels.activate("made-up-token", 0);
    toplevels.roundtrip();
    sleep(Duration::from_millis(500));
    eprintln!("nested niri: a made-up token: focused {:?}", focused_app(&setup));
    assert_eq!(focused_app(&setup).as_deref(), Some("kachel.test.b"), "a made-up token does not focus a");

    // The token of a click, used at once: a is focused.
    let mut pointer = VirtualPointer::connect(&setup.runtime_dir(), setup.var("WAYLAND_DISPLAY"));
    click_node(&mut pointer, &socket, "ask");
    let first = wait_for_token(&socket, None);
    toplevels.activate(&first, 0);
    toplevels.roundtrip();
    wait_for("niri to focus a with the token of the click", || focused_app(&setup).as_deref() == Some("kachel.test.a"));
    eprintln!(
        "nested niri: the token of a click, used at once ({} bytes): focused {:?}",
        first.len(),
        focused_app(&setup)
    );

    // The token of another click, used 3 s after it: b is focused again first.
    setup.niri_action(&["focus-window", "--id", &b.to_string()]);
    wait_for("niri to focus b again", || focused_app(&setup).as_deref() == Some("kachel.test.b"));
    click_node(&mut pointer, &socket, "ask");
    let later = wait_for_token(&socket, Some(&first));
    sleep(Duration::from_secs(3));
    toplevels.activate(&later, 0);
    toplevels.roundtrip();
    sleep(Duration::from_millis(500));
    eprintln!("nested niri: a token used 3 s after its click (a is {a}, b is {b}): focused {:?}", focused_app(&setup));

    drop(toplevels);
    drop(pointer);
    drop(bar);
    drop(setup);
    remove_test_dir(&base);
}

#[test]
fn the_sample_bar_runs_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("bar");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let app = base.join("app");
    fs::create_dir_all(&app).expect("the directory of the app is created");
    let (socket, bar) = run_bar(&setup, &app, &output);

    // The workspaces of the bar are those of niri, before and after a window opens and when the focus moves.
    assert_eq!(bar_indices(&surfaces(&socket), &output), niri_indices(&setup, &output), "the bar lists the workspaces");
    let before = niri_indices(&setup, &output);

    // The focused workspace button shows its fill on the screenshot, just inside its left edge, and the same pixel
    // lower down (outside the bar) does not.
    let shot = app.join("bar.ppm");
    let accent = fill_of(&surfaces(&socket), "ws-1").expect("the focused workspace button has a fill");
    wait_for("the focused workspace button to show its fill on the screenshot", || {
        left_edge_shows(&setup, &surfaces(&socket), "ws-1", &output, &shot)
    });

    // A pointer click on the window demo opens the demo window, which niri lists.
    let mut pointer = VirtualPointer::connect(&setup.runtime_dir(), setup.var("WAYLAND_DISPLAY"));
    let at = centre_of(&surfaces(&socket), "window-demo").expect("the window demo is on the bar");
    pointer.move_to(at.0, at.1, OUTPUT_SIZE);
    sleep(Duration::from_millis(300));
    pointer.press();
    pointer.release();
    wait_for("the demo window to be listed by niri", || {
        setup.niri_json(&["windows"]).as_array().is_some_and(|ws| ws.iter().any(|w| w["app_id"] == "kachel.demo"))
    });

    // The typed name arrives in the demo window's field, and the greeting shows it. The keys go to the focused window,
    // so the test waits until niri focuses the demo window.
    wait_for("niri to focus the demo window", || {
        setup
            .niri_json(&["windows"])
            .as_array()
            .is_some_and(|ws| ws.iter().any(|w| w["app_id"] == "kachel.demo" && w["is_focused"] == true))
    });
    // The name goes in fast, without a delay between the letters: a letter that a fast sequence loses is a defect
    // (#260).
    type_text(&setup, "Ada Lovelace");
    wait_for("the greeting to show the typed name", || {
        try_surfaces(&socket).is_some_and(|s| {
            find_id(&s, "demo-greeting").is_some_and(|node| node["props"]["text"] == "Hello, Ada Lovelace!")
        })
    });

    // The workspaces follow niri once more: the list changes when the window is on the first one, and the focus moves.
    assert_ne!(niri_indices(&setup, &output), before, "the window on the first workspace adds one to the list");
    wait_for("the bar to list the workspaces of niri", || {
        bar_indices(&surfaces(&socket), &output) == niri_indices(&setup, &output)
    });
    let focused = focused_workspace(&setup, &output);
    setup.niri_action(&["focus-workspace-down"]);
    wait_for("niri to move the focus to another workspace", || focused_workspace(&setup, &output) != focused);
    // The bar follows: the focused fill moves to the other button, on the inspector and on the screenshot.
    wait_for("the bar to move the focused fill to ws-2", || {
        let tree = surfaces(&socket);
        fill_of(&tree, "ws-2").is_some_and(|fill| near(fill, accent))
            && fill_of(&tree, "ws-1").is_some_and(|fill| !near(fill, accent))
            && left_edge_shows(&setup, &tree, "ws-2", &output, &shot)
    });

    drop(bar);
    drop(setup);
    remove_test_dir(&base);
}

/// The processes whose command line or environment names `dir`, found in /proc.
fn processes_naming(dir: &Path) -> Vec<String> {
    let needle = dir.to_string_lossy().into_owned();
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return found;
    };
    for entry in entries.filter_map(|e| e.ok()) {
        let pid = entry.file_name().to_string_lossy().into_owned();
        if !pid.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let names = |file: &str| {
            fs::read(format!("/proc/{pid}/{file}"))
                .map(|bytes| String::from_utf8_lossy(&bytes).replace('\0', " "))
                .unwrap_or_default()
        };
        if names("cmdline").contains(&needle) || names("environ").contains(&needle) {
            found.push(format!("{pid}: {}", names("cmdline")));
        }
    }
    found
}

/// Waits until no process names `dir`, for at most ten seconds; returns the ones that remain.
fn wait_for_nothing_naming(dir: &Path) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let found = processes_naming(dir);
        if found.is_empty() || Instant::now() >= deadline {
            return found;
        }
        sleep(Duration::from_millis(100));
    }
}

#[test]
fn the_setup_leaves_nothing_behind() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

    // Ended by the guard: the script ends its children with it.
    let base = test_dir("left");
    {
        let setup = NestedNiri::start(&base);
        assert!(!processes_naming(&base).is_empty(), "the setup runs");
        drop(setup);
    }
    assert_eq!(wait_for_nothing_naming(&base), Vec::<String>::new(), "after the guard is dropped");
    remove_test_dir(&base);

    // Killed with SIGKILL: the children end with their script, through PR_SET_PDEATHSIG.
    let base = test_dir("killed");
    let mut setup = NestedNiri::start(&base);
    unsafe { libc::kill(setup.child.id() as libc::pid_t, libc::SIGKILL) };
    let _ = setup.child.wait();
    assert_eq!(wait_for_nothing_naming(&base), Vec::<String>::new(), "after the script is killed");
    remove_test_dir(&base);
}

#[test]
fn the_setup_reports_a_server_that_does_not_start() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("broken");
    let config = base.with_extension("kdl");
    fs::write(&config, "this is not a niri configuration {\n").expect("the broken configuration is written");
    let started = Instant::now();
    let setup = NestedNiri::try_start(&base, Some(&config));
    let why = match setup {
        Ok(_) => panic!("a broken niri configuration gives a setup"),
        Err(why) => why,
    };
    assert!(started.elapsed() < READY, "the script gives up in time");
    assert!(
        why.contains("niri configuration is not valid") && why.contains("niri.log"),
        "the message names the configuration and its log: {why}"
    );
    assert_eq!(wait_for_nothing_naming(&base), Vec::<String>::new(), "a setup that does not start leaves nothing");
    let _ = fs::remove_file(&config);
    remove_test_dir(&base);
}

/// `scripts/nested-niri.sh DIR ARGS` in the background, its stderr in `DIR.err`; it ends with the test process
/// (SIGTERM).
fn script(dir: &Path, args: &[&str]) -> Child {
    let err = fs::File::create(dir.with_extension("err")).expect("the stderr of the script is created");
    Command::new("setpriv")
        .args(["--pdeathsig", "TERM", SCRIPT])
        .arg(dir)
        .args(args)
        .env_remove("NESTED_NIRI_CONFIG")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(err)
        .spawn()
        .expect("the setup script starts")
}

#[test]
fn a_command_ends_with_the_setup() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

    // The script ends with the exit code of the command, and leaves nothing behind.
    let base = test_dir("exit");
    let status = script(&base, &["--", "sh", "-c", "exit 7"]).wait().expect("the script ends");
    assert_eq!(status.code(), Some(7), "the script ends with the exit code of the command");
    assert_eq!(wait_for_nothing_naming(&base), Vec::<String>::new(), "nothing is left after the command");
    remove_test_dir(&base);

    // SIGTERM while `sleep 100` runs: the script ends within ten seconds, and the command with it.
    let base = test_dir("term");
    let mut child = script(&base, &["--", "sleep", "100"]);
    wait_for("the command to run in the setup", || {
        processes_naming(&base).iter().any(|line| line.split_once(": ").is_some_and(|(_, cmd)| cmd == "sleep 100 "))
    });
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
    let started = Instant::now();
    loop {
        if child.try_wait().expect("the script is waited for").is_some() {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(10), "the script ends within ten seconds of SIGTERM");
        sleep(Duration::from_millis(100));
    }
    assert_eq!(wait_for_nothing_naming(&base), Vec::<String>::new(), "nothing is left after SIGTERM");
    remove_test_dir(&base);
}

#[test]
fn the_directory_of_the_setup_must_be_short() {
    let base = std::env::temp_dir().join(format!("kn{}-{}", std::process::id(), "x".repeat(80)));
    let status = script(&base, &[]).wait().expect("the script ends");
    assert_eq!(status.code(), Some(2), "a directory of more than 70 bytes is refused with exit code 2");
    let err = fs::read_to_string(base.with_extension("err")).unwrap_or_default();
    assert!(err.contains("too long"), "the message says why: {err}");
    remove_test_dir(&base);
}
