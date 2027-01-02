//! Hot reload of a headless shell (SPEC 10.6, ADR 0034, ADR 0053), driven through its inspector socket. Each test copies its
//! program into its own scratch directory and edits the file there. The shell runs in the background and is killed when a
//! test ends, also when the test fails. Every wait has a timeout.
//!
//! The clock is held by `--inspect-socket`: a reload is due 100 ms after an edit on the fake clock, so each test advances the
//! clock with `clock.advance` once the edit is seen (`reload.status` shows it pending).
//!
//! Every test runs on both backends (ADR 0049): as `interp::NAME` on `--backend=interp` and as `jit::NAME` on `--backend=jit`.

mod common;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use common::WithBackend;
use serde_json::{json, Value as Json};

const CLOCK: &str = r#"{"start": "2026-12-19T10:00:00Z", "until": "2026-12-19T10:00:05Z"}"#;

/// The example bar of `examples/bar/`: its three files (the calendar is the third since #125).
const EXAMPLE_MAIN: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/bar/main.kl"));
const EXAMPLE_BAR: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/bar/bar.kl"));
const EXAMPLE_CALENDAR: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/bar/calendar.kl"));
/// The picture of the clock's pill (M7-10): the bar paints it with `Image`, so the scratch copy needs it too.
const EXAMPLE_PILL: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/bar/pill.png"));
/// Every `.kl` file of the example bar in the scratch directory `dir`: its files import its packages.
fn write_example_packages(dir: &Path) {
    copy_sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/bar"), dir);
}

fn copy_sources(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("the directory is made");
    for entry in fs::read_dir(from).expect("the example bar is readable") {
        let path = entry.expect("an entry of the directory").path();
        let target = to.join(path.file_name().expect("the entry has a name"));
        // The links of the lock program (`lock/theme` and the like) are kept as links (#310).
        if path.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(&path).expect("the link is read"), &target)
                .expect("the link is made");
        } else if path.is_dir() {
            copy_sources(&path, &target);
        } else if path.extension().is_some_and(|ext| ext == "kl") {
            fs::copy(&path, &target).expect("the source file is copied");
        }
    }
}

/// A scratch directory of one test on one backend. Its name is short: a Unix socket path has a length limit.
fn scratch(name: &str, backend: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kr-{}-{name}-{backend}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a scratch directory");
    dir
}

/// A bar on HEADLESS-1 whose root is `root`, the rest of the program being `body`.
fn bar(body: &str, root: &str) -> String {
    bar_in_main(body, "", root)
}

/// As `bar`, with `statements` (indented lines) before `shell.bar` in `main`.
fn bar_in_main(body: &str, statements: &str, root: &str) -> String {
    format!(
        r#"import "kachel/shell"

{body}
pub fn main()
{statements}  shell.bar({{output = "HEADLESS-1", anchor = Top, height = 30px}}, {root})
end
"#
    )
}

/// The construct of `tests/golden/run/jit_fallback_let_captured`: a polymorphic local that a lambda captures. The JIT
/// refuses it with W0011, so a program that has it runs on the interpreter (ADR 0059, point 2).
const REFUSED: &str =
    "fn refused(): int\n  let pair_id = fn(x) x end\n  let twice = fn() pair_id(1) end\n  twice()\nend\n\n";

/// `main` calls `refused`, so the JIT refuses the program.
const CALL_REFUSED: &str = "  let n = refused()\n";

/// A bar whose one text is `text`.
fn text_bar(text: &str) -> String {
    bar(&format!("component Bar()\n  Text {{ text = \"{text}\" }}\nend\n"), "Bar {}")
}

/// A bar with a grey box, and after its fill `extra` (a paint, written with its leading comma, or nothing).
fn shader_bar(extra: &str) -> String {
    bar(
        &format!("component Bar()\n  Box {{ id = \"badge\", width = 40px, height = 20px, paint = [Fill(#111111ff){extra}] }}\nend\n"),
        "Bar {}",
    )
}

/// The file of a shader paint that an edit adds: a tint times a strength, as the `Params` of the file say.
const ADDED_SHADER: &str = "struct Params {\n    strength: f32,\n    tint: vec4f,\n}\n\n\
                            fn paint(in: Input, p: Params) -> vec4f {\n    return p.tint * p.strength;\n}\n";

/// A bar whose one text is the seconds of the clock, which the clock updates (as the ticker of the event loop tests does).
fn seconds_bar() -> String {
    r#"import "kachel/shell"
import "std/time"

component Ticker()
  Text { text = time.format(time.now(1s), "%S") }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Ticker {})
end
"#
    .to_string()
}

/// A headless shell of the program in `dir/main.kl` on `backend`, in the background, with its inspector socket in `dir`.
/// Killed on drop.
struct Shell {
    child: Child,
    socket: PathBuf,
    dir: PathBuf,
}

impl Shell {
    fn start(dir: &Path, program: &str, backend: &str) -> Shell {
        Shell::start_with(dir, program, backend, &[])
    }

    /// As `start`, with the extra arguments of `kachel run` (before the path of the program). The backend `"default"` passes
    /// no `--backend` flag, so the default backend runs (the JIT, with the W0011 fallback to the interpreter).
    fn start_with(dir: &Path, program: &str, backend: &str, extra: &[&str]) -> Shell {
        Shell::start_clock(dir, program, backend, extra, true)
    }

    /// As `start`, on the real clock: no `--fake time`, so a timer runs on the wall clock (#122).
    fn start_real_clock(dir: &Path, program: &str, backend: &str) -> Shell {
        Shell::start_clock(dir, program, backend, &[], false)
    }

    fn start_clock(dir: &Path, program: &str, backend: &str, extra: &[&str], fake: bool) -> Shell {
        Shell::start_env(dir, program, backend, extra, fake, &[])
    }

    /// As `start_clock`, with the environment entries `env` for the shell (a test that reads the files of a home directory
    /// sets `HOME` and the `XDG_*` directories, so that no file of the real home is touched).
    fn start_env(dir: &Path, program: &str, backend: &str, extra: &[&str], fake: bool, env: &[(&str, &str)]) -> Shell {
        fs::write(dir.join("main.kl"), program).expect("the program is written");
        fs::write(dir.join("clock.json"), CLOCK).expect("the clock is written");
        let socket = dir.join("s.sock");
        let mut command = common::kachel();
        command.envs(env.iter().copied()).current_dir(dir).args(["run", "--headless", "--inspect-socket"]).arg(&socket);
        if fake {
            command.args(["--fake", "time=clock.json"]);
        }
        if backend != "default" {
            command.with_backend(backend);
        }
        let child = command
            .args(extra)
            // The project is the directory, so that every `.kl` file in it is part of the program (the example bar has two).
            .arg(".")
            .stdout(Stdio::null())
            .stderr(fs::File::create(dir.join("shell.err")).expect("the stderr file"))
            .spawn()
            .expect("the shell starts");
        let mut shell = Shell { child, socket, dir: dir.to_path_buf() };
        let deadline = Instant::now() + Duration::from_secs(30);
        while rpc(&shell.socket, "tree", json!({})).is_err() {
            if let Ok(Some(status)) = shell.child.try_wait() {
                panic!("the shell exited before it answered ({status})");
            }
            assert!(Instant::now() < deadline, "the shell did not answer within 30 s");
            std::thread::sleep(Duration::from_millis(20));
        }
        shell
    }

    /// The result of a request. A request that cannot connect is retried for
    /// up to 20 s; an error of the shell is a panic.
    fn call(&self, method: &str, params: Json) -> Json {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            match rpc(&self.socket, method, params.clone()) {
                Ok(answer) => {
                    assert!(answer.get("error").is_none(), "{method} failed: {answer}");
                    return answer["result"].clone();
                }
                Err(e) => {
                    assert!(Instant::now() < deadline, "{method} did not answer within 20 s: {e}");
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
    }

    /// Replaces the program with `program` (the file is written in place, as an editor does).
    fn edit(&self, program: &str) {
        fs::write(self.dir.join("main.kl"), program).expect("the edit is written");
    }

    /// Waits until `condition` holds for the status of the reload (`reload.status`), for at most 10 s.
    fn wait_for(&self, condition: impl Fn() -> bool, what: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !condition() {
            assert!(Instant::now() < deadline, "{what} within 10 s");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Waits until the edit is seen, advances the clock past the debounce, and waits for the reload to be done (ADR 0034).
    /// Returns the status of the reload.
    fn reload(&self) -> Json {
        let before = self.status()["generation"].as_u64().expect("a generation");
        self.wait_for(|| self.status()["pending"] == true, "the edit is seen");
        self.call("clock.advance", json!({"by": 100}));
        self.wait_for(|| self.status()["generation"].as_u64() != Some(before), "the reload runs");
        self.status()
    }

    /// Writes `program`, then reloads (see `reload`).
    fn reload_after(&self, program: &str) -> Json {
        self.edit(program);
        self.reload()
    }

    /// The `change` of the `backend` answer: the state of the change to compiled code of the current generation.
    fn backend_change(&self) -> String {
        self.call("backend", json!({}))["change"].as_str().expect("the change is a text").to_string()
    }

    /// The value of the `state` `name` of the component at `path`, as JSON (`state.get`).
    fn state(&self, path: &str, name: &str) -> Json {
        self.call("state.get", json!({"path": path}))["state"][name].clone()
    }

    fn status(&self) -> Json {
        self.call("reload.status", json!({}))
    }

    /// The number of frames the bar on HEADLESS-1 has presented (the `frames` of its scene).
    fn frames(&self) -> u64 {
        self.call("tree", json!({}))["surfaces"]["bar-HEADLESS-1"]["frames"].as_u64().expect("the frames of the bar")
    }

    /// The number of W0011 warnings in the stderr of the shell: a generation the JIT refuses prints one (ADR 0059).
    fn w0011_count(&self) -> usize {
        fs::read_to_string(self.dir.join("shell.err"))
            .expect("the stderr of the shell is read")
            .lines()
            .filter(|line| line.contains("W0011"))
            .count()
    }

    /// The texts of the `Text` nodes of the surfaces in the tree, in order.
    fn texts(&self) -> Vec<String> {
        let tree = self.call("tree", json!({}));
        let mut texts = Vec::new();
        for scene in tree["surfaces"].as_object().into_iter().flat_map(|s| s.values()) {
            collect_texts(&scene["root"], &mut texts);
        }
        texts
    }

    /// The `Image` paints of the surfaces in the tree, in the scene form (`{file, fit, slice, size, state}`, M7-12).
    fn images(&self) -> Vec<Json> {
        let tree = self.call("tree", json!({}));
        let mut images = Vec::new();
        for scene in tree["surfaces"].as_object().into_iter().flat_map(|s| s.values()) {
            collect_images(&scene["root"], &mut images);
        }
        images
    }

    /// The `Image` paint of the picture: its state and its size in pixels (zero unless it is ready), `None` when the
    /// tree shows no picture.
    fn picture(&self) -> Option<(String, (f64, f64))> {
        let image = self.images().into_iter().next()?;
        let size = image["size"].as_array().map(|size| (size[0].as_f64(), size[1].as_f64()));
        let size = match size {
            Some((Some(w), Some(h))) => (w, h),
            _ => (0.0, 0.0),
        };
        Some((image["state"].as_str()?.to_string(), size))
    }

    /// The number of `W0017` lines on the stderr of the shell.
    fn w0017_count(&self) -> usize {
        fs::read_to_string(self.dir.join("shell.err")).unwrap_or_default().matches("warning[W0017]").count()
    }

    /// The `Shader` paints of the surfaces in the tree, in the scene form (`{file, params, state}`, ADR 0079).
    fn shaders(&self) -> Vec<Json> {
        let tree = self.call("tree", json!({}));
        let mut shaders = Vec::new();
        for scene in tree["surfaces"].as_object().into_iter().flat_map(|s| s.values()) {
            collect_shaders(&scene["root"], &mut shaders);
        }
        shaders
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The `Shader` values of a scene node and its children, as `Shell::shaders` gives them.
fn collect_shaders(node: &Json, out: &mut Vec<Json>) {
    if let Some(shader) = node.pointer("/props/paint").and_then(Json::as_array) {
        out.extend(shader.iter().filter_map(|paint| paint.get("Shader").cloned()));
    }
    for child in node["children"].as_array().into_iter().flatten() {
        collect_shaders(child, out);
    }
}

/// The `Image` paints of a scene node and its children, as `Shell::images` gives them (M7-12).
fn collect_images(node: &Json, out: &mut Vec<Json>) {
    if let Some(paint) = node.pointer("/props/paint").and_then(Json::as_array) {
        out.extend(paint.iter().filter_map(|paint| paint.get("Image").cloned()));
    }
    for child in node["children"].as_array().into_iter().flatten() {
        collect_images(child, out);
    }
}

fn collect_texts(node: &Json, out: &mut Vec<String>) {
    if let Some(text) = node.pointer("/props/text").and_then(Json::as_str) {
        out.push(text.to_string());
    }
    for child in node["children"].as_array().into_iter().flatten() {
        collect_texts(child, out);
    }
}

/// `kachel inspect --socket SOCKET ARGS`, as a process (#122): the answer as the CLI gives it.
fn inspect_cli(socket: &Path, args: &[&str]) -> std::process::Output {
    common::kachel().arg("inspect").arg("--socket").arg(socket).args(args).output().expect("kachel inspect runs")
}

fn stderr_of(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// One request on the socket: the response, or the reason the socket did not answer.
fn rpc(socket: &Path, method: &str, params: Json) -> Result<Json, String> {
    let mut stream = UnixStream::connect(socket).map_err(|e| e.to_string())?;
    stream.set_read_timeout(Some(Duration::from_secs(10))).map_err(|e| e.to_string())?;
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    writeln!(stream, "{request}").map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line).map_err(|e| e.to_string())?;
    serde_json::from_str(&line).map_err(|e| e.to_string())
}

fn an_edit_of_a_text_shows_in_the_next_tree(backend: &str) {
    let dir = scratch("text", backend);
    let shell = Shell::start(&dir, &text_bar("one"), backend);
    assert_eq!(shell.texts(), vec!["one".to_string()]);

    shell.edit(&text_bar("two"));
    shell.reload();

    assert_eq!(shell.texts(), vec!["two".to_string()], "the next tree shows the edit");
}

/// An edit of `main.kl` that adds a shader paint of a file that no program used before is shown after the reload (ADR 0079).
/// The reload reads the program and the file it names.
fn a_shader_added_by_an_edit_is_shown_after_the_reload(backend: &str) {
    let dir = scratch("shader", backend);
    let shell = Shell::start(&dir, &shader_bar(""), backend);
    assert!(shell.shaders().is_empty(), "no shader before the edit");

    fs::write(dir.join("added.wgsl"), ADDED_SHADER).expect("the shader file is written");
    shell.edit(&shader_bar(", Shader(\"added.wgsl\", {strength = 0.5, tint = #ff0000ff})"));
    shell.reload();

    assert_eq!(
        shell.shaders(),
        vec![json!({"file": "added.wgsl", "params": {"strength": 0.5, "tint": "#ff0000ff"}, "state": "ready"})],
        "the next tree shows the new shader with its file and parameters"
    );
}

/// The shader file of the look tests: one colour for every pixel of the box, without parameters (ADR 0079).
fn look_shader(colour: &str) -> String {
    format!("fn paint(in: Input) -> vec4f {{\n    return vec4f({colour});\n}}\n")
}

const RED: &str = "1.0, 0.0, 0.0, 1.0";
const GREEN: &str = "0.0, 1.0, 0.0, 1.0";

/// A bar with a `Counter` whose state is kept by the reloads of the look tests, and a box that paints with `look.wgsl`.
fn shader_look_bar() -> String {
    bar(
        "component Counter()\n  state count = 0\n  Text { text = \"counter\" }\nend\n\n\
         component Bar()\n  Column {\n    Counter {},\n    Box { id = \"badge\", width = 40px, height = 20px, \
         paint = [Shader(\"look.wgsl\")] },\n  }\nend\n",
        "Bar {}",
    )
}

/// The PNG of the screen of the shell, as `kachel inspect screenshot --out` writes it (#122). The file is named `name`.
fn screenshot(shell: &Shell, name: &str) -> Vec<u8> {
    let path = shell.dir.join(format!("{name}.png"));
    let output = inspect_cli(
        &shell.socket,
        &["screenshot", "surface=bar-HEADLESS-1", "--out", path.to_str().expect("a UTF-8 path")],
    );
    assert!(output.status.success(), "the screenshot is taken: {}", stderr_of(&output));
    fs::read(&path).expect("the PNG is written")
}

/// An edit of a shader file that the program names is shown after the reload, and the `state` of the shell is kept
/// (#173).
fn a_shader_file_edit_shows_the_new_look_and_keeps_the_state(backend: &str) {
    let dir = scratch("shader_edit", backend);
    fs::write(dir.join("look.wgsl"), look_shader(RED)).expect("the shader file is written");
    let shell = Shell::start(&dir, &shader_look_bar(), backend);
    shell.call("state.set", json!({"path": "Bar/Counter", "name": "count", "value": 2}));
    let red = screenshot(&shell, "red");

    fs::write(dir.join("look.wgsl"), look_shader(GREEN)).expect("the shader file is edited");
    shell.reload();
    shell.wait_for(|| screenshot(&shell, "green") != red, "the new look is shown");

    assert_eq!(shell.status()["generation"], 2, "the reload ran");
    assert_eq!(shell.state("Bar/Counter", "count"), json!(2), "the state is kept");
}

/// A faulty shader file is a failed check (#173): its diagnostic is in `reload.status` and on stderr, the running look
/// stays, and the next good version is taken.
fn a_faulty_shader_file_keeps_the_old_look_and_reports_the_diagnostic(backend: &str) {
    let dir = scratch("shader_faulty", backend);
    fs::write(dir.join("look.wgsl"), look_shader(RED)).expect("the shader file is written");
    let shell = Shell::start(&dir, &shader_look_bar(), backend);
    let red = screenshot(&shell, "red");

    fs::write(dir.join("look.wgsl"), "fn paint(in: Input) -> vec4f {\n    return vec4f(1.0, 0.0,\n}\n")
        .expect("the faulty shader file is written");
    shell.wait_for(|| shell.status()["pending"] == true, "the edit is seen");
    shell.call("clock.advance", json!({"by": 100}));
    shell.wait_for(|| shell.status()["ok"] == false, "the check reports the error");

    let status = shell.status();
    assert_eq!(status["generation"], 1, "the running version stays: {status}");
    assert_eq!(status["diagnostics"][0]["code"], "E0337", "{status}");
    assert!(status["diagnostics"][0]["file"].as_str().is_some_and(|f| f.ends_with("look.wgsl")), "{status}");
    let stderr = fs::read_to_string(dir.join("shell.err")).expect("the stderr of the shell is read");
    assert!(stderr.contains("E0337") && stderr.contains("look.wgsl"), "the diagnostic is printed: {stderr}");
    assert_eq!(screenshot(&shell, "faulty"), red, "the old look stays");

    fs::write(dir.join("look.wgsl"), look_shader(GREEN)).expect("the good shader file is written");
    let answer = shell.call("reload", json!({}));
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(answer["generation"], 2, "{answer}");
    shell.wait_for(|| screenshot(&shell, "green") != red, "the next good version is shown");
}

/// A shader file that the program names and that is deleted is E0336 at the call, and the running look stays (#173).
fn a_deleted_shader_file_keeps_the_old_look_and_reports_the_diagnostic(backend: &str) {
    let dir = scratch("shader_deleted", backend);
    fs::write(dir.join("look.wgsl"), look_shader(RED)).expect("the shader file is written");
    let shell = Shell::start(&dir, &shader_look_bar(), backend);
    let red = screenshot(&shell, "red");

    fs::remove_file(dir.join("look.wgsl")).expect("the shader file is deleted");
    shell.wait_for(|| shell.status()["pending"] == true, "the deletion is seen");
    shell.call("clock.advance", json!({"by": 100}));
    shell.wait_for(|| shell.status()["ok"] == false, "the check reports the error");

    let status = shell.status();
    assert_eq!(status["generation"], 1, "the running version stays: {status}");
    assert_eq!(status["diagnostics"][0]["code"], "E0336", "{status}");
    assert_eq!(screenshot(&shell, "deleted"), red, "the old look stays");
}

/// A `Params` record of a shader file that changes without an edit of the program is E0338 in the program (#173).
fn a_changed_params_of_a_shader_file_is_reported_in_the_program(backend: &str) {
    let dir = scratch("shader_params", backend);
    fs::write(dir.join("look.wgsl"), ADDED_SHADER).expect("the shader file is written");
    let shell = Shell::start(&dir, &shader_bar(", Shader(\"look.wgsl\", {strength = 0.5, tint = #ff0000ff})"), backend);
    let before = shell.shaders();
    assert_eq!(before.len(), 1, "the shader is shown before the edit");

    fs::write(
        dir.join("look.wgsl"),
        "struct Params {\n    strength: f32,\n}\n\nfn paint(in: Input, p: Params) -> vec4f {\n    return vec4f(p.strength);\n}\n",
    )
    .expect("the shader file is edited");
    shell.wait_for(|| shell.status()["pending"] == true, "the edit is seen");
    shell.call("clock.advance", json!({"by": 100}));
    shell.wait_for(|| shell.status()["ok"] == false, "the check reports the error");

    let status = shell.status();
    assert_eq!(status["generation"], 1, "the running version stays: {status}");
    assert_eq!(status["diagnostics"][0]["code"], "E0338", "{status}");
    assert_eq!(shell.shaders(), before, "the old shader stays");
}

/// A Kachel function `look` that paints the box in `colour` (ADR 0083, #193). `top` is put before the components.
fn look_function(colour: &str) -> String {
    format!("fn look(input)\n  vec4({colour})\nend\n\n")
}

/// A bar with a `Counter` whose state the Kachel-shader tests keep, and a box painted with `Shader(look)`; `top` holds
/// the declarations of the program (the function `look`, or the imports and the functions of a package).
fn kachel_look_bar(top: &str) -> String {
    bar(
        &format!(
            "{top}component Counter()\n  state count = 0\n  Text {{ text = \"counter\" }}\nend\n\n\
             component Bar()\n  Column {{\n    Counter {{}},\n    Box {{ id = \"badge\", \
             width = 40px, height = 20px, paint = [Shader(look)] }},\n  }}\nend\n"
        ),
        "Bar {}",
    )
}

/// An edit of a Kachel shader function in `main.kl` is a reload like any other: the new look is shown and the state is
/// kept (ADR 0083; ADR 0034).
fn a_kachel_shader_function_edit_shows_the_new_look_and_keeps_the_state(backend: &str) {
    let dir = scratch("kachel_edit", backend);
    let shell = Shell::start(&dir, &kachel_look_bar(&look_function(RED)), backend);
    shell.call("state.set", json!({"path": "Bar/Counter", "name": "count", "value": 2}));
    let red = screenshot(&shell, "red");

    shell.edit(&kachel_look_bar(&look_function(GREEN)));
    shell.reload();
    shell.wait_for(|| screenshot(&shell, "green") != red, "the new look is shown");

    assert_eq!(shell.status()["generation"], 2, "the reload ran");
    assert_eq!(shell.state("Bar/Counter", "count"), json!(2), "the state is kept");
}

/// A helper of a function in another package is an edit of that package's file: the reload shows the new look of the
/// shader that calls it, and keeps the state (ADR 0083, #193).
fn an_edited_helper_of_another_package_shows_the_new_look_and_keeps_the_state(backend: &str) {
    let dir = scratch("kachel_helper", backend);
    fs::create_dir_all(dir.join("geo/looks")).expect("the package directory");
    let looks =
        |colour: &str| format!("pub fn fade(input)\n  tint(input)\nend\n\nfn tint(input)\n  vec4({colour})\nend\n");
    fs::write(dir.join("geo/looks/looks.kl"), looks(RED)).expect("the package is written");
    let main = |top: &str| {
        format!(
            "import \"kachel/shell\"\n\nimport \"geo/looks\"\n\n{top}component Counter()\n  state count = 0\n  \
             Text {{ text = \"counter\" }}\nend\n\ncomponent Bar()\n  Column {{\n    Counter {{}},\n    \
             Box {{ id = \"badge\", width = 40px, height = 20px, paint = [Shader(looks.fade)] }},\n  }}\nend\n\n\
             pub fn main()\n  shell.bar({{output = \"HEADLESS-1\", anchor = Top, height = 30px}}, Bar {{}})\nend\n"
        )
    };
    let shell = Shell::start(&dir, &main(""), backend);
    shell.call("state.set", json!({"path": "Bar/Counter", "name": "count", "value": 2}));
    let red = screenshot(&shell, "red");

    fs::write(dir.join("geo/looks/looks.kl"), looks(GREEN)).expect("the package is edited");
    shell.reload();
    shell.wait_for(|| screenshot(&shell, "green") != red, "the new look is shown");

    assert_eq!(shell.status()["generation"], 2, "the reload ran");
    assert_eq!(shell.state("Bar/Counter", "count"), json!(2), "the state is kept");
}

/// A faulty Kachel shader keeps the running look and reports its code in `reload.status` and on stderr: one that the
/// GPU cannot run (E0346, a string) and one that reads a field the input does not have (E0345). The next good version
/// is taken (ADR 0083; #173).
fn a_faulty_kachel_shader_keeps_the_old_look_and_reports_the_code(backend: &str) {
    let dir = scratch("kachel_faulty", backend);
    let shell = Shell::start(&dir, &kachel_look_bar(&look_function(RED)), backend);
    let red = screenshot(&shell, "red");

    let refused = "fn look(input)\n  let s = \"x\"\n  vec4(1.0, 0.0, 0.0, 1.0)\nend\n\n";
    let unknown = "fn look(input)\n  vec4(input.nope, 0.0, 0.0, 1.0)\nend\n\n";
    for (top, code) in [(refused, "E0346"), (unknown, "E0345")] {
        shell.edit(&kachel_look_bar(top));
        shell.wait_for(|| shell.status()["pending"] == true, "the edit is seen");
        shell.call("clock.advance", json!({"by": 100}));
        shell.wait_for(|| shell.status()["ok"] == false, "the check reports the error");

        let status = shell.status();
        assert_eq!(status["generation"], 1, "the running version stays: {status}");
        assert_eq!(status["diagnostics"][0]["code"], code, "{status}");
        let stderr = fs::read_to_string(dir.join("shell.err")).expect("the stderr of the shell is read");
        assert!(stderr.contains(code), "the diagnostic is printed: {stderr}");
        assert_eq!(screenshot(&shell, "faulty"), red, "the old look stays");
    }

    shell.edit(&kachel_look_bar(&look_function(GREEN)));
    let answer = shell.call("reload", json!({}));
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(answer["generation"], 2, "{answer}");
    shell.wait_for(|| screenshot(&shell, "green") != red, "the next good version is shown");
}

/// After an edit a name can belong to another shader (ADR 0083): `same` is used with floats (`fn same`) and with colours
/// (`fn same #2`); without the floats the shader of the colours is `fn same`. The reload shows what a new start shows.
fn a_renumbered_kachel_shader_is_not_taken_for_the_old_one(backend: &str) {
    let program = |first: &str| {
        let shader = "fn same(input, p)\n  if p.a == p.b then vec4(1.0, 0.0, 0.0, 1.0) \
                      else vec4(0.0, 1.0, 0.0, 1.0) end\nend\n\n";
        let colours = "{a = #0000ffff, b = #000000ff}";
        let first = if first.is_empty() { colours } else { first };
        bar(
            &format!(
                "{shader}component Bar()\n  Row {{\n    Box {{ width = 40px, height = 20px, paint = \
                 [Shader(same, {first})] }},\n    Box {{ width = 40px, height = 20px, paint = \
                 [Shader(same, {colours})] }},\n  }}\nend\n"
            ),
            "Bar {}",
        )
    };
    let shell = Shell::start(&scratch("kachel_renumber", backend), &program("{a = 0.5, b = 0.5}"), backend);
    let before = screenshot(&shell, "before");
    shell.edit(&program(""));
    shell.reload();
    shell.wait_for(|| screenshot(&shell, "after") != before, "the new look is shown");

    let fresh = Shell::start(&scratch("kachel_renumber_fresh", backend), &program(""), backend);
    assert_eq!(screenshot(&shell, "after"), screenshot(&fresh, "fresh"), "the reload shows what a new start shows");
}

/// A bar with a `Counter` (whose state line is `state`) and a text `label` below it.
fn counter_bar(label: &str, state: &str) -> String {
    state_bar("", state, label)
}

/// As `counter_bar`, with `top` (imports and declarations) before the components.
fn state_bar(top: &str, state: &str, label: &str) -> String {
    bar(&counter_body(top, state, label), "Bar {}")
}

/// The declarations of `state_bar` (its `bar` is not part of them).
fn counter_body(top: &str, state: &str, label: &str) -> String {
    format!(
        "{top}component Counter()\n  {state}\n  Text {{ text = \"counter\" }}\nend\n\n\
         component Bar()\n  Column {{\n    Counter {{}},\n    Text {{ text = \"{label}\" }},\n  }}\nend\n"
    )
}

/// A bar like `state_bar` whose program declares `refused` and whose `main` calls it: the JIT refuses the program (W0011).
fn refused_state_bar(state: &str, label: &str) -> String {
    bar_in_main(&counter_body(REFUSED, state, label), CALL_REFUSED, "Bar {}")
}

fn no_reload_keeps_the_running_version(backend: &str) {
    let dir = scratch("no_reload", backend);
    let shell = Shell::start_with(&dir, &text_bar("one"), backend, &["--no-reload"]);

    shell.edit(&text_bar("two"));
    // The edit is seen by the watch when the loop waits, and a clock advance would run the reload: with `--no-reload` it
    // does not run.
    std::thread::sleep(Duration::from_millis(200));
    shell.call("clock.advance", json!({"by": 1000}));

    let status = shell.status();
    assert_eq!(status["generation"], 1, "{status}");
    assert_eq!(status["pending"], false, "nothing is watched: {status}");
    assert_eq!(shell.texts(), vec!["one".to_string()], "the running version stays");
}

fn a_bar_is_reused_across_a_reload(backend: &str) {
    let dir = scratch("bar_reuse", backend);
    let shell = Shell::start(&dir, &text_bar("one"), backend);
    let before = shell.frames();

    // The new program opens the bar on the same output again: it is the same surface, so its frames go on counting.
    shell.reload_after(&text_bar("two"));

    assert!(shell.frames() > before, "the bar was reopened: its frame count went on from {before}");
}

/// A bar whose root is a `Scroll` of 40 px with `boxes` boxes of 30 px in `colour`: the content is 30 px times `boxes` long.
fn scroll_bar(boxes: usize, colour: &str) -> String {
    let items: String = (0..boxes)
        .map(|_| format!("      Box {{ width = 100px, height = 30px, paint = [Fill({colour})] }},\n"))
        .collect();
    format!(
        r#"import "kachel/shell"

component Bar()
  Scroll {{ width = 100px, height = 40px,
{items}  }}
end

pub fn main()
  shell.bar({{output = "HEADLESS-1", anchor = Top, height = 40px}}, Bar {{}})
end
"#
    )
}

/// The `scroll` of the first node of `node` that has one, in the order of the children (ADR 0100): its extent and offset.
fn find_scroll(node: &Json) -> Json {
    if let Some(scroll) = node.get("scroll") {
        return scroll.clone();
    }
    let children = node["children"].as_array().map_or(&[][..], Vec::as_slice);
    children.iter().map(find_scroll).find(|scroll| !scroll.is_null()).unwrap_or(Json::Null)
}

/// A scroll keeps its offset across a reload (ADR 0100, point 10): the offset of the `Scroll` of the bar stays with the same
/// content, and is limited again when the new content is shorter.
fn a_scroll_keeps_its_offset_across_a_reload_and_is_limited_by_shorter_content(backend: &str) {
    let dir = scratch("scroll_reload", backend);
    let shell = Shell::start(&dir, &scroll_bar(6, "#38bdf8ff"), backend);
    // Six boxes are 180 px long and the view 40 px: the offset is limited to 140 px, and 60 px are asked.
    let moved = shell.call("scroll", json!({"surface": "bar-HEADLESS-1", "x": 10, "y": 10, "dy": 60}));
    assert_eq!(moved["scrolled"]["offset"], json!(60.0), "{backend}: the wheel moved the scroll: {moved}");

    shell.reload_after(&scroll_bar(6, "#22c55eff"));
    let offset = |shell: &Shell| {
        let tree = shell.call("tree", json!({}));
        find_scroll(&tree["surfaces"]["bar-HEADLESS-1"]["root"])["offset"].clone()
    };
    assert_eq!(offset(&shell), json!(60.0), "{backend}: the same content keeps the offset");

    // Three boxes are 90 px long: the offset is limited to 50 px by the new layout.
    shell.reload_after(&scroll_bar(3, "#22c55eff"));
    assert_eq!(offset(&shell), json!(50.0), "{backend}: shorter content limits the offset");
}

/// A bar with a `TextField` whose text is the state `name`, `width` px wide.
fn field_bar(width: usize) -> String {
    let body = format!(
        r#"component Bar()
  state name = ""
  TextField {{ text = name, width = {width}px, on_change = fn(t) name = t end }}
end
"#
    );
    bar_in_main(&body, "", "Bar {}")
}

/// A `TextField` keeps its text and its cursor across a reload, and takes keys again after it (ADR 0101, point 3).
fn a_text_field_keeps_its_cursor_across_a_reload(backend: &str) {
    let dir = scratch("field_reload", backend);
    let shell = Shell::start(&dir, &field_bar(200), backend);
    let key = |key: &str, text: &str| shell.call("key", json!({"surface": "bar-HEADLESS-1", "key": key, "text": text}));
    let field = || shell.call("tree", json!({}))["surfaces"]["bar-HEADLESS-1"]["root"].to_string();
    key("Tab", "");
    for letter in ["a", "b", "c"] {
        key(letter, letter);
    }
    key("Left", "");
    let before = field();
    assert!(before.contains(r#""cursor":2"#) && before.contains(r#""text":"abc""#), "{backend}: {before}");

    shell.reload_after(&field_bar(160));
    let after = field();
    assert!(after.contains(r#""cursor":2"#) && after.contains(r#""text":"abc""#), "{backend}: {after}");

    // Tab puts the cursor at the end, and the next letter goes to the new program.
    key("Tab", "");
    key("d", "d");
    let typed = field();
    assert!(typed.contains(r#""cursor":4"#) && typed.contains(r#""text":"abcd""#), "{backend}: {typed}");
}

/// The bar of `field_bar`, whose field has `autofocus` (ADR 0101, point 8).
fn autofocus_field_bar(width: usize) -> String {
    let body = format!(
        r#"component Bar()
  state name = ""
  TextField {{ text = name, width = {width}px, autofocus = true, on_change = fn(t) name = t end }}
end
"#
    );
    bar_in_main(&body, "", "Bar {}")
}

/// A `TextField` with `autofocus` takes the first key without a click or a Tab, and keeps its cursor across a reload. A
/// reload drops the focus of every node, and a field that is kept does not take it again (ADR 0101, points 3 and 8).
fn an_autofocus_field_takes_the_first_key_and_keeps_its_cursor_across_a_reload(backend: &str) {
    let dir = scratch("autofocus_reload", backend);
    let shell = Shell::start(&dir, &autofocus_field_bar(200), backend);
    let key = |key: &str, text: &str| shell.call("key", json!({"surface": "bar-HEADLESS-1", "key": key, "text": text}));
    let field = || shell.call("tree", json!({}))["surfaces"]["bar-HEADLESS-1"]["root"].to_string();
    for letter in ["a", "b", "c"] {
        key(letter, letter);
    }
    key("Left", "");
    let before = field();
    assert!(before.contains(r#""cursor":2"#) && before.contains(r#""text":"abc""#), "{backend}: {before}");

    shell.reload_after(&autofocus_field_bar(160));
    let after = field();
    assert!(after.contains(r#""cursor":2"#) && after.contains(r#""text":"abc""#), "{backend}: {after}");

    // The reload dropped the focus: the next key is not handled by the field, and the text stays as it was.
    let reply = key("d", "d");
    assert!(reply["handled_by"].is_null(), "{backend}: the field does not take the key after a reload: {reply}");
    let kept = field();
    assert!(kept.contains(r#""cursor":2"#) && kept.contains(r#""text":"abc""#), "{backend}: {kept}");
}

/// The clipboard of a headless run is kept across a reload: the program's new version pastes what the run copied before
/// it (ADR 0101, #255, point 13).
fn a_clipboard_is_kept_across_a_reload(backend: &str) {
    let dir = scratch("clipboard_reload", backend);
    let shell = Shell::start(&dir, &field_bar(200), backend);
    let before = shell.call("clipboard.set", json!({"text": "kept"}));
    assert_eq!(before, json!({"set": true}), "{backend}: the clipboard is set");

    shell.reload_after(&field_bar(160));
    let after = shell.call("clipboard.get", json!({}));
    assert_eq!(after, json!({"text": "kept"}), "{backend}: the clipboard is still there after the reload");
}

/// A watch of `kachel/idle` is kept across a reload (ADR 0118, #311): a source of the same time in the new version starts
/// with the value of the watch, so a text that was idle is still idle after the reload.
fn an_idle_watch_is_kept_across_a_reload(backend: &str) {
    let dir = scratch("idle_reload", backend);
    fs::write(dir.join("idle.json"), r#"{"input_ms": []}"#).expect("the fake idle is written");
    let program = |version: u32| {
        format!(
            r#"import "kachel/shell"
import "kachel/idle"

pub fn main()
  shell.bar({{output = "HEADLESS-1", anchor = Top, height = 40px}}, Bar {{}})
end

fn word(now_idle: bool): string
  if now_idle then "idle" else "active" end
end

component Bar()
  Column {{ align = Stretch,
    Text {{ id = "idle", text = "2s {{word(idle.longer_than(2s))}}" }},
  }}
end

-- version {version}
"#
        )
    };
    let text = |shell: &Shell| shell.call("tree", json!({})).to_string();
    let shell = Shell::start_with(&dir, &program(1), backend, &["--fake", "idle=idle.json"]);
    shell.call("clock.advance", json!({"by": 2500}));
    assert!(text(&shell).contains("2s idle"), "{backend}: the watch of 2 s is idle at 2500 ms");

    shell.reload_after(&program(2));
    assert!(text(&shell).contains("2s idle"), "{backend}: the watch is still idle after the reload");
}

/// A night light that is on is given back at a reload to a program that no longer uses `kachel/nightlight` (ADR 0121, #347): the
/// user has no switch for it any more. (That a program which still uses it keeps it is in the golden `inspect/nightlight_reload`.)
fn a_night_light_is_given_back_when_the_program_no_longer_uses_it(backend: &str) {
    let dir = scratch("nightlight_reload", backend);
    fs::write(dir.join("nightlight.json"), r#"{"outputs": ["eDP-1"]}"#).expect("the fake night light is written");
    let program = r#"import "kachel/shell"
import "kachel/nightlight"

pub fn main()
  nightlight.set(4000, 0s)
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 40px}, Bar {})
end

component Bar()
  Text { text = "with" }
end
"#;
    let shell = Shell::start_with(&dir, program, backend, &["--fake", "nightlight=nightlight.json"]);
    let log = || shell.call("fake.log", json!({"service": "nightlight"})).to_string();
    assert!(log().contains("4000"), "{backend}: the night light is on: {}", log());
    assert!(!log().contains("off"), "{backend}: nothing is given back yet: {}", log());

    shell.reload_after(&text_bar("without"));
    assert!(log().contains(r#""off""#), "{backend}: the colours are given back: {}", log());
}

/// Windows of a bar (`bar_body`) and of `shell.window` (`host_body`), in the column of a component each.
fn windows_shell(bar_body: &str, host_body: &str) -> String {
    let body = format!(
        r#"component Counter({{label}})
  state count = 0
  Text {{ text = "{{label}} {{count}}" }}
end

component Bar()
  Row {{ {bar_body} }}
end

component Host()
  Column {{ {host_body} }}
end
"#
    );
    bar_in_main(&body, "  shell.window(Host {})\n", "Bar {}")
}

/// A window with the app id `id` and a `Counter`.
fn counter_window(id: &str, label: &str) -> String {
    format!(
        "Window {{ title = \"{label}\", app_id = \"{id}\", width = 200px, height = 100px, on_close = fn() end, \
         Counter {{ label = \"{label}\" }} }},"
    )
}

fn a_window_keeps_its_surface_its_size_and_its_state_across_a_reload(backend: &str) {
    let dir = scratch("window_reuse", backend);
    let host = format!("{}{}", counter_window("notes", "notes"), counter_window("gone", "gone"));
    let shell = Shell::start(&dir, &windows_shell(&counter_window("tools", "tools"), &host), backend);
    let surfaces = || shell.call("tree", json!({}))["surfaces"].clone();
    let named = |surfaces: &Json, app_id: &str| {
        let all = surfaces.as_object().expect("the surfaces");
        all.iter().find(|(_, scene)| scene["app_id"] == app_id).map(|(name, scene)| (name.clone(), scene.clone()))
    };
    let before = surfaces();
    let (notes, _) = named(&before, "notes").expect("the window of `shell.window`");
    let (tools, _) = named(&before, "tools").expect("the window of the bar");
    assert!(named(&before, "gone").is_some(), "the second window of `shell.window`");
    for (name, width) in [(&notes, 500), (&tools, 400)] {
        shell.call("window", json!({"surface": name, "action": "resize", "width": width, "height": 300}));
    }
    shell.call("state.set", json!({"path": "Bar/Counter", "name": "count", "value": 2}));
    let before = surfaces();
    let frames = |scene: &Json| scene["frames"].as_u64().expect("the frames");

    // The edit changes a text and a title, puts a node before each window, so its place in the tree is another one, and
    // renders the second window no more.
    let text = "Text { text = \"new\" },";
    let bar = format!("{text}{}", counter_window("tools", "tools two"));
    shell.reload_after(&windows_shell(&bar, &format!("{text}{}", counter_window("notes", "notes two"))));

    let after = surfaces();
    for (id, name, width) in [("notes", &notes, 500.0), ("tools", &tools, 400.0)] {
        let (now, scene) = named(&after, id).unwrap_or_else(|| panic!("the window `{id}` stays: {after}"));
        assert_eq!(&now, name, "the window keeps its name");
        assert_eq!(scene["size"]["w"].as_f64(), Some(width), "the window `{id}` keeps its size");
        assert_eq!(scene["title"], format!("{id} two"), "the window `{id}` shows the edit");
        assert!(frames(&scene) > frames(&before[name]), "the window `{id}` keeps its surface: its frames go on");
    }
    assert!(named(&after, "gone").is_none(), "the window that is not rendered any more is closed: {after}");
    assert_eq!(shell.state("Bar/Counter", "count"), json!(2), "the state in the window is kept");
    let texts = shell.texts();
    assert!(texts.contains(&"tools two 2".to_string()), "the state is shown: {texts:?}");

    // A second reload with no change of the tree: each window is found by its place.
    shell.reload_after(&windows_shell(&bar, &format!("{text}{}", counter_window("notes", "notes three"))));
    let last = surfaces();
    assert_eq!(last[&notes]["title"], "notes three");
    assert_eq!(last[&notes]["size"]["w"].as_f64(), Some(500.0));

    // The element of `shell.window` has no picture.
    let refused = rpc(&shell.socket, "screenshot", json!({"surface": "host-1"})).expect("an answer").to_string();
    assert!(refused.contains("has no picture"), "{refused}");

    // Without `shell.window` its windows are closed.
    shell.reload_after(&text_bar("one"));
    let none = surfaces();
    assert_eq!(none.as_object().expect("the surfaces").len(), 1, "only the bar is left: {none}");
}

fn a_state_survives_an_edit_elsewhere(backend: &str) {
    let dir = scratch("state_keeps", backend);
    let shell = Shell::start(&dir, &counter_bar("one", "state count = 0"), backend);
    shell.call("state.set", json!({"path": "Bar/Counter", "name": "count", "value": 2}));

    shell.reload_after(&counter_bar("two", "state count = 0"));

    assert_eq!(shell.texts(), vec!["counter".to_string(), "two".to_string()], "the edit is shown");
    assert_eq!(shell.state("Bar/Counter", "count"), json!(2), "the state is kept");
}

/// A component below a region keeps its state across an edit elsewhere (ADR 0108, point 4): the body of `Bar` is an
/// `if`, and `Counter` is in its branch, so the reload makes the region again with the same state.
fn a_component_below_a_component_body_if_keeps_its_state_across_an_edit(backend: &str) {
    let dir = scratch("region_state", backend);
    let program = |label: &str| {
        bar(
            &format!(
                "component Counter()\n  state count = 0\n  Text {{ text = \"counter\" }}\nend\n\n\
                 component Bar()\n  if true then\n    Row {{ Counter {{}}, Text {{ text = \"{label}\" }} }}\n  \
                 else\n    \
                 Text {{ text = \"off\" }}\n  end\nend\n"
            ),
            "Bar {}",
        )
    };
    let shell = Shell::start(&dir, &program("one"), backend);
    shell.call("state.set", json!({"path": "Bar/Counter", "name": "count", "value": 2}));

    shell.reload_after(&program("two"));

    assert_eq!(shell.texts(), vec!["counter".to_string(), "two".to_string()], "the edit is shown");
    assert_eq!(shell.state("Bar/Counter", "count"), json!(2), "the state is kept");
}

fn a_state_is_reset_when_its_type_changes(backend: &str) {
    let dir = scratch("state_resets", backend);
    let shell = Shell::start(&dir, &counter_bar("one", "state count = 0"), backend);
    shell.call("state.set", json!({"path": "Bar/Counter", "name": "count", "value": 2}));

    shell.reload_after(&counter_bar("one", "state count = \"start\""));

    assert_eq!(shell.state("Bar/Counter", "count"), json!("start"), "the new type starts from its initializer");
}

/// A bar whose text is `show` of the value that the generic `load` decodes at the type its call gives it (ADR 0124): an
/// edit that gives the call another type changes what is decoded.
fn decoded_bar(call: &str) -> String {
    bar(
        &format!(
            "import \"std/json\"\n\nfn load(text: string, default: a): a where serde a\n  match json.decode(text)\n    Ok(value) => value\n    Err(_) => default\n  end\nend\n\ncomponent Bar()\n  Text {{ text = show({call}) }}\nend\n"
        ),
        "Bar {}",
    )
}

/// The type of a generic decode is the one its call gives it, also after an edit that changes that type (ADR 0124): the
/// reload analyses the new call and decodes at its type.
fn a_generic_decode_follows_the_type_of_its_call_after_an_edit(backend: &str) {
    let dir = scratch("generic_decode", backend);
    let shell = Shell::start(&dir, &decoded_bar("load(\"7\", 0)"), backend);
    assert_eq!(shell.texts(), vec!["7".to_string()], "the int of the first call");
    shell.reload_after(&decoded_bar("load(\"[1]\", [0])"));
    assert_eq!(shell.texts(), vec!["[1]".to_string()], "the edit gives the call an array, and the decode follows");
}

/// A bar whose `Bar` has the state `pos`, of the initial value `init`, and a text that names it.
fn vector_state_bar(init: &str, label: &str) -> String {
    bar(&format!("component Bar()\n  state pos = {init}\n  Text {{ text = \"{label}\" }}\nend\n"), "Bar {}")
}

/// A vector in a `state` (ADR 0084) is kept by an edit elsewhere in the program: the JSON array it was set to is read
/// back as it was.
fn a_vector_state_survives_an_edit_elsewhere(backend: &str) {
    let dir = scratch("vector_state_kept", backend);
    let shell = Shell::start(&dir, &vector_state_bar("vec2(0.0, 0.0)", "one"), backend);
    shell.call("state.set", json!({"path": "Bar", "name": "pos", "value": [3.0, 4.0]}));

    shell.reload_after(&vector_state_bar("vec2(0.0, 0.0)", "two"));

    assert_eq!(shell.texts(), vec!["two".to_string()], "the edit is shown");
    assert_eq!(shell.state("Bar", "pos"), json!([3.0, 4.0]), "the vector is kept");
}

/// A vector state whose type changes (here `Vec2` to `Vec3`) starts from its new initializer, as any other type does.
fn a_vector_state_is_reset_when_its_type_changes(backend: &str) {
    let dir = scratch("vector_state_resets", backend);
    let shell = Shell::start(&dir, &vector_state_bar("vec2(0.0, 0.0)", "one"), backend);
    shell.call("state.set", json!({"path": "Bar", "name": "pos", "value": [3.0, 4.0]}));

    shell.reload_after(&vector_state_bar("vec3(1.0, 2.0, 3.0)", "one"));

    assert_eq!(shell.state("Bar", "pos"), json!([1.0, 2.0, 3.0]), "the new type starts from its initializer");
}

/// A bar whose `Matcher` has a state `matcher`, the compiled `pattern` (a `Result`), and shows whether it matches "xaax".
fn regex_bar(pattern: &str) -> String {
    bar(
        &format!(
            "import \"std/re\"\nimport \"std/result\"\n\n\
             component Matcher()\n  state matcher = re.compile(\"{pattern}\")\n  \
             Text {{ text = if result.unwrap_or(result.map(matcher, fn(r: Regex): bool re.is_match(r, \"xaax\") end), false) then \"match\" else \"no match\" end }}\n\
             end\n\ncomponent Bar()\n  Matcher {{}}\nend\n"
        ),
        "Bar {}",
    )
}

/// A regex is a value like any other: a `state` that holds one keeps it across a reload, and its initializer is not run
/// again (ADR 0053, point 3). A regex has no JSON form, so the text shows what it matches.
fn a_regex_in_state_survives_a_reload(backend: &str) {
    let dir = scratch("state_regex", backend);
    let shell = Shell::start(&dir, &regex_bar("a+"), backend);
    assert_eq!(shell.texts(), vec!["match".to_string()], "the initializer compiled the pattern");

    shell.reload_after(&regex_bar("b+"));

    assert_eq!(shell.texts(), vec!["match".to_string()], "the regex is kept: the new initializer is not run");
}

/// Records and arrays are carried by value too: the values set in the old generation are the values of the new one.
fn records_and_arrays_in_state_survive_a_reload(backend: &str) {
    let dir = scratch("state_records", backend);
    let state = "state point = {x = 1, y = 2}\n  state items = [1, 2]";
    let shell = Shell::start(&dir, &state_bar("", state, "one"), backend);
    shell.call("state.set", json!({"path": "Bar/Counter", "name": "point", "value": {"x": 5, "y": 6}}));
    shell.call("state.set", json!({"path": "Bar/Counter", "name": "items", "value": [7, 8, 9]}));

    shell.reload_after(&state_bar("", "state point = {x = 0, y = 0}\n  state items = [0]", "two"));

    assert_eq!(shell.state("Bar/Counter", "point"), json!({"x": 5, "y": 6}), "the record is kept");
    assert_eq!(shell.state("Bar/Counter", "items"), json!([7, 8, 9]), "the array is kept");
}

/// An enum value is kept while its enum is unchanged, and it is reset when a variant is added or renamed (ADR 0053,
/// point 3: the fingerprint names the variants).
fn an_enum_in_state_is_reset_when_its_variants_change(backend: &str) {
    let dir = scratch("state_enum", backend);
    let enum_on_off = "enum Mode\n  On\n  Off\nend\n\n";
    let shell = Shell::start(&dir, &state_bar(enum_on_off, "state mode = On", "one"), backend);
    shell.call("state.set", json!({"path": "Bar/Counter", "name": "mode", "value": "Off"}));

    shell.reload_after(&state_bar(enum_on_off, "state mode = On", "two"));
    assert_eq!(shell.state("Bar/Counter", "mode"), json!("Off"), "the enum is unchanged: the value is kept");

    let enum_added = "enum Mode\n  On\n  Off\n  Auto\nend\n\n";
    shell.reload_after(&state_bar(enum_added, "state mode = On", "three"));
    assert_eq!(shell.state("Bar/Counter", "mode"), json!("On"), "a variant was added: the state starts again");

    shell.call("state.set", json!({"path": "Bar/Counter", "name": "mode", "value": "Auto"}));
    let enum_renamed = "enum Mode\n  On\n  Idle\n  Auto\nend\n\n";
    shell.reload_after(&state_bar(enum_renamed, "state mode = On", "four"));
    assert_eq!(shell.state("Bar/Counter", "mode"), json!("On"), "a variant was renamed: the state starts again");
}

/// A closure in state (ADR 0053, points 4 and 7): the interpreter does not carry it, so the new initializer runs; the JIT
/// carries it with its code, so the closure of the old generation runs until the state is replaced.
fn a_closure_in_state_is_carried_on_the_jit_only(backend: &str) {
    let dir = scratch("state_closure", backend);
    let shell = Shell::start(&dir, &closure_bar("old"), backend);
    assert_eq!(shell.texts(), vec!["old".to_string()], "the closure is the initializer");
    // A `change` shell changes to the JIT at its second turn, which its first request has already reached: the reload then
    // runs on the JIT, and the old generation's state is carried as the JIT carries it.
    if backend == "change" {
        assert_eq!(shell.backend_change(), "done", "the shell is on the JIT before the reload");
    }
    shell.reload_after(&closure_bar("new"));
    let expected = if backend == "interp" { "new" } else { "old" };
    assert_eq!(shell.texts(), vec![expected.to_string()], "the state of the old generation is kept on the JIT only");
}

/// A closure that a state holds, made by compiled code on the default shell (which changes to the JIT at its start), survives a
/// reload that the state keeps: the closure after the reload is the OLD one, and the answer of `backend` is the JIT. The
/// reload takes today's way, as the interpreter cannot adopt a state with a closure (ADR 0053, point 8; ADR 0110, #282 point 2).
#[test]
fn a_closure_made_by_compiled_code_is_kept_across_a_reload_of_the_default_shell() {
    let dir = scratch("default_closure", "default");
    let shell = Shell::start(&dir, &closure_bar("old"), "default");
    shell.wait_for(|| shell.backend_change() == "done", "the shell changed to compiled code");
    assert_eq!(shell.texts(), vec!["old".to_string()], "the closure is the initializer");
    shell.reload_after(&closure_bar("new"));
    assert_eq!(shell.texts(), vec!["old".to_string()], "the closure of the old generation is kept");
    assert_eq!(shell.call("backend", json!({}))["running"], "jit", "the reload is on the JIT");
}

/// A bar whose `Desk` can hold a function in a state, as a program does that answers a question later (ADR 0116): the state
/// is empty until `asked` is true. The text is a count of the same record, which a reload has to keep.
fn answer_bar(asked: bool, label: &str) -> String {
    let answer = if asked { "Some(fn(): string \"yes\" end)" } else { "None" };
    bar(
        &format!(
            "type Desk = {{count: int, answer: Option[fn() -> string]}}\n\n\
             component Bar()\n  state desk: Desk = {{count = 0, answer = {answer}}}\n  \
             Text {{ text = \"{label} {{desk.count}}\", on_click = fn() desk = {{desk with count = desk.count + 1}} end }}\nend\n"
        ),
        "Bar {}",
    )
}

/// A state that could hold a function but holds none now is kept by every backend, and the reload of a default shell starts
/// on the interpreter as any other (#305): the value decides, not the type. With a function in it the reload starts on the JIT.
#[test]
fn a_state_without_a_function_in_it_keeps_the_fast_reload() {
    for (asked, change) in [(false, "done"), (true, "none")] {
        let dir = scratch(&format!("answer_{asked}"), "default");
        let shell = Shell::start(&dir, &answer_bar(asked, "one"), "default");
        shell.wait_for(|| shell.backend_change() == "done", "the first change is applied");
        shell.call("click", json!({"surface": "bar-HEADLESS-1", "x": 2, "y": 2}));
        shell.wait_for(|| shell.texts() == vec!["one 1".to_string()], "the click counts");
        shell.reload_after(&answer_bar(asked, "two"));
        assert_eq!(shell.texts(), vec!["two 1".to_string()], "the state is kept, with a function in it: {asked}");
        shell.wait_for(|| shell.backend_change() == change, "the reload takes its way");
    }
    let dir = scratch("answer_interp", "interp");
    let shell = Shell::start(&dir, &answer_bar(false, "one"), "interp");
    shell.call("click", json!({"surface": "bar-HEADLESS-1", "x": 2, "y": 2}));
    shell.wait_for(|| shell.texts() == vec!["one 1".to_string()], "the click counts");
    shell.reload_after(&answer_bar(false, "two"));
    assert_eq!(shell.texts(), vec!["two 1".to_string()], "the interpreter keeps the state too");
}

/// The status of a reload of a default shell (ADR 0031, ADR 0110 "Reloads (#282)", point 4): `change` is the state of `backend`,
/// `ms` is set once the new generation has drawn its first frame, and `compiled` is the count of the change that the reload made.
#[test]
fn reload_status_gives_the_change_and_the_time_of_the_first_frame() {
    let dir = scratch("status_change", "default");
    let shell = Shell::start(&dir, &text_bar("one"), "default");
    shell.wait_for(|| shell.backend_change() == "done", "the first change is applied");
    shell.reload_after(&text_bar("two"));
    shell.wait_for(|| shell.status()["ms"].is_u64(), "the time of the reload is set at the first frame");
    shell.wait_for(|| shell.backend_change() == "done", "the change of the reload is applied");
    let status = shell.status();
    assert_eq!(status["change"], "done", "reload.status gives the change of the generation: {status}");
    assert_eq!(
        status["compiled"],
        shell.call("backend", json!({}))["instances"],
        "the count is the change's: {status}"
    );
}

/// A closure in state still runs after a reload that changes only the text elsewhere, on both backends (ADR 0053, point 7).
fn a_closure_in_state_runs_after_an_edit_elsewhere(backend: &str) {
    let dir = scratch("closure_elsewhere", backend);
    let shell = Shell::start(&dir, &greeter_bar("old", "one"), backend);
    assert_eq!(shell.texts(), vec!["old".to_string(), "one".to_string()]);
    shell.reload_after(&greeter_bar("old", "two"));
    assert_eq!(shell.status()["generation"], 2, "the reload ran");
    assert_eq!(shell.texts(), vec!["old".to_string(), "two".to_string()], "the closure runs and the edit is shown");
}

/// A bar whose `Greeter` has a state `greet` (a closure that returns `greeting`) and a text `label` below it.
fn greeter_bar(greeting: &str, label: &str) -> String {
    bar(
        &format!(
            "component Greeter()\n  state greet = fn(): string \"{greeting}\" end\n  Text {{ text = greet() }}\nend\n\n\
             component Bar()\n  Column {{\n    Greeter {{}},\n    Text {{ text = \"{label}\" }},\n  }}\nend\n"
        ),
        "Bar {}",
    )
}

/// A bar whose `Greeter` has a state `greet`, a closure that returns `greeting`, and shows what it returns.
fn closure_bar(greeting: &str) -> String {
    bar(
        &format!(
            "component Greeter()\n  state greet = fn(): string \"{greeting}\" end\n  Text {{ text = greet() }}\nend\n\n\
             component Bar()\n  Greeter {{}}\nend\n"
        ),
        "Bar {}",
    )
}

fn an_edit_with_a_type_error_keeps_the_old_tree_and_reports_the_diagnostic(backend: &str) {
    let dir = scratch("type_error", backend);
    let shell = Shell::start(&dir, &text_bar("one"), backend);

    // A text is a string: the number is a type error, so nothing is replaced.
    shell.edit(&bar("component Bar()\n  Text { text = 1 }\nend\n", "Bar {}"));
    shell.wait_for(|| shell.status()["pending"] == true, "the edit is seen");
    shell.call("clock.advance", json!({"by": 100}));
    shell.wait_for(|| shell.status()["ok"] == false, "the check reports the error");

    let status = shell.status();
    assert_eq!(status["generation"], 1, "the running version stays: {status}");
    assert_eq!(status["pending"], false, "the check ran: {status}");
    let diagnostics = status["diagnostics"].as_array().expect("the diagnostics are a list");
    assert!(!diagnostics.is_empty(), "the error is reported: {status}");
    assert_eq!(diagnostics[0]["severity"], "error", "{status}");
    assert_eq!(shell.texts(), vec!["one".to_string()], "the old tree is still shown");

    // A fixed edit reloads, and the diagnostics of the failed check are gone.
    shell.reload_after(&text_bar("two"));
    let status = shell.status();
    assert_eq!(status["ok"], true, "{status}");
    assert_eq!(status["generation"], 2, "{status}");
    assert_eq!(shell.texts(), vec!["two".to_string()]);
}

/// The clock goes on across a reload (ADR 0053, point 1): the virtual time reached before the reload is the start of the
/// next generation, so the seconds shown do not start again at 0.
fn virtual_time_goes_on_across_a_reload(backend: &str) {
    let dir = scratch("virtual_time", backend);
    let shell = Shell::start(&dir, &seconds_bar(), backend);
    assert_eq!(shell.texts(), vec!["00".to_string()], "the clock starts at its start");
    shell.call("clock.advance", json!({"by": 3000}));
    assert_eq!(shell.texts(), vec!["03".to_string()]);

    // A comment is an edit: the program is reloaded, and the reload waits 100 ms of fake time.
    shell.reload_after(&format!("{}-- an edit\n", seconds_bar()));
    assert_eq!(shell.status()["generation"], 2, "the reload ran");
    assert_eq!(
        shell.texts(),
        vec!["03".to_string()],
        "the clock of the new generation starts where the old one stopped"
    );

    shell.call("clock.advance", json!({"by": 900}));
    assert_eq!(shell.texts(), vec!["04".to_string()], "the clock goes on after the reload");
}

/// The reload time of one file of the example bar (ADR 0053, point 2, "Amended (#322)"): `reload.status` gives it in ms. The
/// first reload also does work that later ones find done, so it has 1.5 s in this build, and the second one is under a
/// second. The numbers are printed (run with `--nocapture`).
fn a_reload_of_one_file_of_the_example_bar_is_fast(backend: &str) {
    let dir = scratch("example_bar", backend);
    fs::write(dir.join("bar.kl"), EXAMPLE_BAR).expect("bar.kl is written");
    fs::write(dir.join("calendar.kl"), EXAMPLE_CALENDAR).expect("calendar.kl is written");
    fs::write(dir.join("pill.png"), EXAMPLE_PILL).expect("pill.png is written");
    write_example_packages(&dir);
    write_wallpaper_package(&dir, EXAMPLE_WALLPAPER);
    fs::write(dir.join("photo.jpg"), BASELINE_JPEG).expect("photo.jpg is written");
    // The clock is in `Kachel Mono` (M7-13): its faces are the bar's `fonts/`.
    fs::create_dir_all(dir.join("fonts")).expect("the fonts directory is made");
    let example_fonts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/bar/fonts");
    for file in ["KachelMono-Regular.ttf", "KachelMono-Bold.ttf", "LICENSE-DejaVu.txt"] {
        fs::copy(example_fonts.join(file), dir.join("fonts").join(file)).expect("a font of the bar is copied");
    }
    let shell = Shell::start(&dir, EXAMPLE_MAIN, backend);
    assert_eq!(shell.status()["ms"], Json::Null, "no reload has run yet");

    let edited = EXAMPLE_BAR.replace("settings.current().clock, hovering)", "settings.current().clock, true)");
    assert_ne!(edited, EXAMPLE_BAR, "the clock of the example has its format from the settings");
    fs::write(dir.join("bar.kl"), edited).expect("the edit is written");
    let status = shell.reload();

    let ms = status["ms"].as_u64().unwrap_or_else(|| panic!("the reload has a time: {status}"));
    println!("reload of examples/bar/bar.kl on {backend}: {ms} ms");
    assert!(ms < 1500, "the first reload took {ms} ms, which is over 1.5 s: {status}");
    assert!(
        shell.texts().iter().any(|text| text.matches(':').count() == 2),
        "the clock shows seconds now: {:?}",
        shell.texts()
    );

    fs::write(dir.join("bar.kl"), EXAMPLE_BAR).expect("the edit is taken back");
    let status = shell.reload();
    let ms = status["ms"].as_u64().unwrap_or_else(|| panic!("the reload has a time: {status}"));
    println!("second reload of examples/bar/bar.kl on {backend}: {ms} ms");
    assert!(ms < 1000, "the second reload took {ms} ms, which is over 1 s: {status}");
}

/// The JIT keeps its compiled code across reloads (ADR 0053, point 5): `reload.status` gives the instances the reload
/// compiled. An edit that changes no instance compiles none, and a one-line edit of the sample bar compiles a few. On the
/// interpreter there is no compilation, so `compiled` stays null. The counts are printed (run with `--nocapture`).
/// The status after a reload. A `change` shell (ADR 0110, #282) compiles in the background after its reload: its count is
/// read once the change is applied.
fn reloaded_status(shell: &Shell, backend: &str) -> Json {
    let status = shell.reload();
    if backend == "change" {
        shell.wait_for(|| shell.backend_change() == "done", "the change of the reload is applied");
        return shell.status();
    }
    status
}

fn a_reload_compiles_only_what_the_edit_changes(backend: &str) {
    let dir = scratch("compiled", backend);
    fs::write(dir.join("bar.kl"), EXAMPLE_BAR).expect("bar.kl is written");
    fs::write(dir.join("calendar.kl"), EXAMPLE_CALENDAR).expect("calendar.kl is written");
    fs::write(dir.join("pill.png"), EXAMPLE_PILL).expect("pill.png is written");
    write_example_packages(&dir);
    write_wallpaper_package(&dir, EXAMPLE_WALLPAPER);
    fs::write(dir.join("photo.jpg"), BASELINE_JPEG).expect("photo.jpg is written");
    let shell = Shell::start(&dir, EXAMPLE_MAIN, backend);
    assert_eq!(shell.status()["compiled"], Json::Null, "no reload has run yet");
    // A comment after the code changes no instance.
    fs::write(dir.join("bar.kl"), format!("{EXAMPLE_BAR}-- an edit\n")).expect("the edit is written");
    let status = reloaded_status(&shell, backend);
    if backend == "interp" {
        assert_eq!(status["compiled"], Json::Null, "the interpreter compiles nothing: {status}");
        return;
    }
    let unchanged = status["compiled"].as_u64().unwrap_or_else(|| panic!("the reload has a count: {status}"));
    println!("reload of examples/bar/bar.kl after a comment on jit: {unchanged} instances compiled");
    assert_eq!(unchanged, 0, "no instance changed: {status}");
    let edited = EXAMPLE_BAR.replace("settings.current().clock, hovering)", "settings.current().clock, true)");
    fs::write(dir.join("bar.kl"), edited).expect("the edit is written");
    let status = reloaded_status(&shell, backend);
    let small = status["compiled"].as_u64().unwrap_or_else(|| panic!("the reload has a count: {status}"));
    println!("reload of examples/bar/bar.kl after a one-line edit on jit: {small} instances compiled");
    // The first compilation of the bar compiled 45 instances at the time of 71-C, and the sample bar grows with the M5 demos;
    // a one-line edit must stay far below that. After #112 (the clock has a state, a branch and a handler) the edit of the
    // clock's format compiles 13 instances, after #117 (a hover handler and a second branch) 17, after #120 (the panel's
    // branch and its closure) 25 (measured with `--nocapture`). The clock hosts the M5 demos, so the count grows with them;
    // the bound stays well below a full compilation of the bar, and #126 measures the finished sample bar.
    assert!(small > 0 && small <= 32, "a one-line edit compiles a few instances, not {small}: {status}");
}

/// The fake niri of the scripted test: one workspace, which a scripted event makes active at 2 s on the fake clock.
const NIRI_FAKE: &str = r#"{
  "outputs": {"HEADLESS-1": {"name": "HEADLESS-1", "make": "Acme", "model": "One", "modes": [], "current_mode": null,
    "is_custom_mode": false, "vrr_supported": false, "vrr_enabled": false,
    "logical": {"x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "transform": "Normal"}}},
  "workspaces": [{"id": 3, "idx": 1, "name": null, "output": "DP-1", "is_urgent": false, "is_active": false, "is_focused": false, "active_window_id": null}],
  "windows": [],
  "events": [{"after_ms": 2000, "event": {"WorkspacesChanged": {"workspaces": [{"id": 3, "idx": 1, "name": null, "output": "DP-1", "is_urgent": false, "is_active": true, "is_focused": false, "active_window_id": null}]}}}]
}"#;

/// A bar that shows whether its workspace is active, and that focuses the workspace 500 ms after `main` runs.
const NIRI_BAR: &str = r#"import "kachel/shell"
import "kachel/niri"
import "std/time"

component Bar()
  Text { text = show(niri.workspaces[0].is_active) }
end

pub fn main()
  time.after(500ms, fn()
    niri.focus_workspace(3)
  end)
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {})
end
"#;

/// The scripted events of the fake niri and its fake log go on across a reload (ADR 0053, point 1): the event due after
/// the reload arrives in the new generation, and the log keeps the action of the old one.
fn scripted_niri_events_and_the_fake_log_go_on_across_a_reload(backend: &str) {
    let dir = scratch("niri_across", backend);
    fs::write(dir.join("fake.json"), NIRI_FAKE).expect("the fake niri file is written");
    let shell = Shell::start_with(&dir, NIRI_BAR, backend, &["--fake", "niri=fake.json"]);
    assert_eq!(shell.texts(), vec!["false".to_string()], "the workspace is not active yet");

    shell.call("clock.advance", json!({"by": 1000}));
    let before = shell.call("fake.log", json!({"service": "niri"}));
    assert_eq!(before.as_array().map(Vec::len), Some(1), "the focus of the first generation is logged: {before}");

    shell.reload_after(&format!("{NIRI_BAR}-- an edit\n"));
    assert_eq!(shell.status()["generation"], 2, "the reload ran");
    shell.call("clock.advance", json!({"by": 2500}));

    assert_eq!(shell.texts(), vec!["true".to_string()], "the scripted event that was due after the reload arrived");
    let after = shell.call("fake.log", json!({"service": "niri"}));
    assert_eq!(
        after,
        json!([
            {"FocusWorkspace": {"reference": {"Id": 3}}},
            {"FocusWorkspace": {"reference": {"Id": 3}}}
        ]),
        "the log of the first generation goes on with the actions of the second"
    );
}

/// The fake audio of the scripted test (#287): the speakers are the default; a scripted event makes HDMI the default at
/// 500 ms, and another gives the default back to the speakers at 3 s on the fake clock.
const AUDIO_FAKE: &str = r#"{
  "devices": [
    {"id": 40, "name": "speakers", "title": "Speakers", "default": true},
    {"id": 41, "name": "hdmi", "title": "HDMI"}],
  "events": [
    {"after_ms": 500, "devices": [
      {"id": 40, "name": "speakers", "title": "Speakers"},
      {"id": 41, "name": "hdmi", "title": "HDMI", "default": true}]},
    {"after_ms": 3000, "devices": [
      {"id": 40, "name": "speakers", "title": "Speakers", "default": true},
      {"id": 41, "name": "hdmi", "title": "HDMI"}]}
  ]
}"#;

/// A bar that shows the title of the default output of `kachel/audio`.
const AUDIO_BAR: &str = r#"import "kachel/shell"
import "kachel/audio"

component Bar()
  Text { text = default_title() }
end

fn default_title(): string
  match audio.output()
    Some(d) => d.title
    None => "none"
  end
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {})
end
"#;

/// The state of `kachel/audio` goes on across a reload (ADR 0113, ADR 0053, point 1): the event that came before the reload
/// is kept by the new generation, and the event that was still waiting arrives in it.
fn scripted_audio_events_go_on_across_a_reload(backend: &str) {
    let dir = scratch("audio_across", backend);
    fs::write(dir.join("audio.json"), AUDIO_FAKE).expect("the fake audio file is written");
    let shell = Shell::start_with(&dir, AUDIO_BAR, backend, &["--fake", "audio=audio.json"]);
    assert_eq!(shell.texts(), vec!["Speakers".to_string()], "the speakers are the default at the start");

    shell.call("clock.advance", json!({"by": 1000}));
    shell.wait_for(|| shell.texts() == vec!["HDMI".to_string()], "the event at 500 ms made HDMI the default");

    shell.reload_after(&format!("{AUDIO_BAR}-- an edit\n"));
    assert_eq!(shell.status()["generation"], 2, "the reload ran");
    assert_eq!(shell.texts(), vec!["HDMI".to_string()], "the new generation keeps the state of the old one");

    shell.call("clock.advance", json!({"by": 2500}));
    shell
        .wait_for(|| shell.texts() == vec!["Speakers".to_string()], "the event that was waiting at the reload arrived");
}

/// A bar of `kachel/audio` sets (#288): a click sets the volume of the output 40 to 0.45, and the text shows the volume of the
/// default output as it is read.
const AUDIO_SET_BAR: &str = r#"import "kachel/shell"
import "kachel/audio"

component Bar()
  state last = "-"
  Column {
    Box {
      id = "up", width = 300px, height = 30px,
      on_click = fn()
        last = match audio.set_volume(40, 0.45) Ok(_) => "ok" Err(reason) => reason end
      end,
      Text { id = "up_label", text = "up {last}" },
    },
    Text { text = volume_text() },
  }
end

fn volume_text(): string
  match audio.output()
    Some(d) => "vol {d.volume}"
    None => "none"
  end
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 60px}, Bar {})
end
"#;

/// A volume that a click sets (#288) goes on across a reload: the new generation reads it, and the fake log keeps the set.
fn a_volume_set_by_a_click_and_the_audio_log_go_on_across_a_reload(backend: &str) {
    let dir = scratch("audio_set_across", backend);
    fs::write(dir.join("audio.json"), AUDIO_FAKE).expect("the fake audio file is written");
    let shell =
        Shell::start_with(&dir, AUDIO_SET_BAR, backend, &["--fake", "audio=audio.json", "--fake-log", "audio.log"]);
    assert_eq!(shell.texts(), vec!["up -".to_string(), "vol 1.0".to_string()], "the speakers start at 1.0");

    click_id(&shell, "bar-HEADLESS-1", "up");
    shell.wait_for(|| shell.texts()[1] == "vol 0.45", "the click sets the volume, and the reading after it shows 0.45");
    assert_eq!(shell.texts()[0], "up ok", "{backend}: the set is answered ok");

    shell.reload_after(&format!("{AUDIO_SET_BAR}-- an edit\n"));
    assert_eq!(shell.status()["generation"], 2, "the reload ran");
    assert_eq!(shell.texts()[1], "vol 0.45", "{backend}: the new generation keeps the volume");

    let log = shell.call("fake.log", json!({"service": "audio"}));
    assert_eq!(
        log,
        json!([{"AudioVolume": {"id": 40, "volume": 0.45}}]),
        "{backend}: the set is in the fake log: {log}"
    );
}

/// A bar of `kachel/audio` cards (#330): a click chooses the port `Front` of the headset output (41), and the text shows the
/// chosen port as it is read.
const AUDIO_CARD_BAR: &str = r#"import "kachel/shell"
import "kachel/audio"
import "std/array"

component Bar()
  state last = "-"
  Column {
    Box {
      id = "up", width = 300px, height = 30px,
      on_click = fn()
        last = match audio.set_port(41, 1) Ok(_) => "ok" Err(reason) => reason end
      end,
      Text { id = "up_label", text = "up {last}" },
    },
    Text { text = chosen_text() },
  }
end

fn chosen_text(): string
  match array.find(audio.ports(41), fn(p) p.chosen end)
    Some(p) => "chosen {p.title}"
    None => "none"
  end
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 60px}, Bar {})
end
"#;

/// The fake file of `AUDIO_CARD_BAR`: a headset card on its profile 1, and its output with two ports, Analog chosen.
const AUDIO_CARD_FAKE: &str = r#"{
  "cards": [{"id": 30, "name": "headset", "profile": 1, "profiles": [{"index": 1, "name": "a2dp"}]}],
  "devices": [{"id": 41, "name": "headset-out", "title": "Headset", "card": 30, "profiles": [1],
               "ports": [{"index": 0, "name": "analog", "title": "Analog"}, {"index": 1, "name": "front", "title": "Front"}],
               "port": 0}]
}
"#;

/// A port that a click chooses (#330) goes on across a reload: the new generation reads it, and the fake log keeps the set.
fn a_port_chosen_by_a_click_goes_on_across_a_reload(backend: &str) {
    let dir = scratch("audio_port_across", backend);
    fs::write(dir.join("audio.json"), AUDIO_CARD_FAKE).expect("the fake audio file is written");
    let shell =
        Shell::start_with(&dir, AUDIO_CARD_BAR, backend, &["--fake", "audio=audio.json", "--fake-log", "audio.log"]);
    assert_eq!(shell.texts(), vec!["up -".to_string(), "chosen Analog".to_string()], "Analog is chosen at the start");

    click_id(&shell, "bar-HEADLESS-1", "up");
    shell.wait_for(|| shell.texts()[1] == "chosen Front", "the click chooses Front, and the reading after it shows it");
    assert_eq!(shell.texts()[0], "up ok", "{backend}: the set is answered ok");

    shell.reload_after(&format!("{AUDIO_CARD_BAR}-- an edit\n"));
    assert_eq!(shell.status()["generation"], 2, "the reload ran");
    assert_eq!(shell.texts()[1], "chosen Front", "{backend}: the new generation keeps the port");

    let log = shell.call("fake.log", json!({"service": "audio"}));
    assert_eq!(log, json!([{"AudioPort": {"id": 41, "port": 1}}]), "{backend}: the set is in the fake log: {log}");
}

/// The fake file of `AUDIO_SETS_BAR`: the headset card with two profiles, its output 41 listed on both, and a playing stream 50.
const AUDIO_SETS_FAKE: &str = r#"{
  "cards": [{"id": 30, "name": "headset", "profile": 1, "profiles": [{"index": 1, "name": "a2dp"}, {"index": 2, "name": "hsp"}]}],
  "devices": [{"id": 41, "name": "headset-out", "title": "Headset", "card": 30, "profiles": [1, 2],
               "ports": [{"index": 0, "name": "analog", "title": "Analog"}], "port": 0}],
  "streams": [{"id": 50, "app": "Player", "title": "A song"}]
}
"#;

/// A bar with three clicks: a balance of 5.0 (limited to 1), a profile (2), and the device of a stream (41). Its texts show the
/// last result, the balance of 41 and the device of 50.
const AUDIO_SETS_BAR: &str = r#"import "kachel/shell"
import "kachel/audio"

component Bar()
  state last = "-"
  Column {
    Box {
      id = "balance", width = 300px, height = 30px,
      on_click = fn()
        last = result_text(audio.set_balance(41, 5.0))
      end,
      Text { text = "balance" },
    },
    Box {
      id = "profile", width = 300px, height = 30px,
      on_click = fn()
        last = result_text(audio.set_profile(30, 2))
      end,
      Text { text = "profile" },
    },
    Box {
      id = "stream", width = 300px, height = 30px,
      on_click = fn()
        last = result_text(audio.set_stream_device(50, Some(41)))
      end,
      Text { text = "stream" },
    },
    Text { text = "last {last}" },
    Text { text = balance_text() },
    Text { text = stream_text() },
  }
end

fn result_text(r: Result[(), string]): string
  match r Ok(_) => "ok" Err(reason) => reason end
end

fn balance_text(): string
  match audio.balance(41) Some(b) => "balance {b}" None => "balance none" end
end

fn stream_text(): string
  match audio.stream_device(50) Some(d) => "stream {d.title}" None => "stream none" end
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 200px}, Bar {})
end
"#;

/// The balance, the profile and the device of a stream that a bar sets (#330) go on across a reload: the texts after it are the
/// same, and the fake log keeps each set once.
fn the_sets_of_a_bar_go_on_across_a_reload(backend: &str) {
    let dir = scratch("audio_sets_across", backend);
    fs::write(dir.join("audio.json"), AUDIO_SETS_FAKE).expect("the fake audio file is written");
    let shell =
        Shell::start_with(&dir, AUDIO_SETS_BAR, backend, &["--fake", "audio=audio.json", "--fake-log", "audio.log"]);
    let text = |prefix: &str| shell.texts().into_iter().find(|t| t.starts_with(prefix)).unwrap_or_default();

    click_id(&shell, "bar-HEADLESS-1", "balance");
    shell.wait_for(|| text("balance ").starts_with("balance 1"), "the balance of 5.0 is shown as 1");
    assert_eq!(text("last "), "last ok", "{backend}: the balance is answered ok");
    click_id(&shell, "bar-HEADLESS-1", "profile");
    shell.wait_for(|| text("last ") == "last ok", "the profile is answered ok");
    click_id(&shell, "bar-HEADLESS-1", "stream");
    shell.wait_for(|| text("stream ") == "stream Headset", "the stream is on the headset");
    let before = shell.texts();

    shell.reload_after(&format!("{AUDIO_SETS_BAR}-- an edit\n"));
    assert_eq!(shell.status()["generation"], 2, "the reload ran");
    assert_eq!(shell.texts(), before, "{backend}: the new generation shows the same");

    let log = shell.call("fake.log", json!({"service": "audio"}));
    assert_eq!(
        log,
        json!([
            {"AudioBalance": {"id": 41, "balance": 1.0}},
            {"AudioProfile": {"card": 30, "profile": 2}},
            {"AudioStreamDevice": {"id": 50, "device": 41}}
        ]),
        "{backend}: each set is in the fake log once: {log}"
    );
}

/// A program of `--fake fs=DIR` (ADR 0093): each generation prints what it reads first, then writes `one` to a note.
const FS_NOTE: &str = r#"import "kachel/shell"
import "std/fs"

pub fn main()
  print(fs.read("~/note.txt"))
  fs.write("~/note.txt", "one", fn(r) end)
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Text { text = "note" })
end
"#;

/// The fake files go on across a reload (ADR 0093, ADR 0053, point 1): the write of the first generation is read by the
/// second one, and the fake log keeps both writes.
fn a_write_before_a_reload_is_read_after_it(backend: &str) {
    let dir = scratch("fs_across", backend);
    fs::create_dir_all(dir.join("disk")).expect("the directory of the fake files");
    let shell = Shell::start_with(&dir, FS_NOTE, backend, &["--fake", "fs=disk"]);
    shell.call("clock.advance", json!({"by": 1000}));
    let first = shell.call("logs", json!({}));
    assert!(first.to_string().contains("Err("), "the first generation finds no note: {first}");

    shell.reload_after(&format!("{FS_NOTE}-- an edit\n"));
    assert_eq!(shell.status()["generation"], 2, "the reload ran");
    shell.call("clock.advance", json!({"by": 1000}));

    let logs = shell.call("logs", json!({}));
    assert!(logs.to_string().contains(r#"Ok(\"one\")"#), "the second generation reads the note of the first: {logs}");
    let log = shell.call("fake.log", json!({"service": "fs"}));
    assert_eq!(log.as_array().map(Vec::len), Some(2), "both writes are in the fake log: {log}");
}

/// A program of `kachel/settings` (#340) whose record has the fields `clock` and `toast`, and `fields` more. `main` starts the
/// settings, makes the change `change` once, and shows the values and the extra field `shown`.
fn settings_program(fields: &str, extra: &str, change: &str, shown: &str) -> String {
    format!(
        r#"import "kachel/settings"
import "kachel/shell"

type Demo = {{clock: string, toast: int{fields}}}

let plan = {{file = settings.file("demo"), defaults = {{clock = "24h", toast = 5{extra}}},
  check = fn(s) Ok(()) end}}

pub fn main()
  settings.start(plan)
  print("{{settings.change(plan, {{settings.current(plan) with {change}}})}}")
  shell.bar({{output = "HEADLESS-1", anchor = Top, height = 30px}}, Text {{ text = shown() }})
end

fn shown(): string
  "{{settings.current(plan).clock}} {{settings.current(plan).toast}}{shown}"
end
"#
    )
}

/// The settings of `kachel/settings` are followed across a reload (ADR 0121, point 6; ADR 0053): the file of the first
/// generation is read by the second, a change made by the first is kept in the file, and a field that the record gets by the
/// edit has its default, while the fields the file gives stay.
fn a_settings_file_is_followed_across_a_reload(backend: &str) {
    let dir = scratch("settings_reload", backend);
    fs::create_dir_all(dir.join("disk/home/user/.config/demo")).expect("the directory of the fake settings");
    fs::write(dir.join("disk/home/user/.config/demo/settings.json"), "{\"clock\": \"12h\"}\n")
        .expect("the settings file");
    let shell = Shell::start_with(&dir, &settings_program("", "", "toast = 9", ""), backend, &["--fake", "fs=disk"]);
    assert_eq!(
        shell.texts(),
        vec!["12h 9".to_string()],
        "{backend}: the first generation reads the file and sets the toast"
    );

    let second =
        settings_program(", label: string", ", label = \"\"", "label = \"x\"", " {settings.current(plan).label}");
    shell.reload_after(&second);
    assert_eq!(shell.status()["generation"], 2, "the reload ran");
    assert_eq!(
        shell.texts(),
        vec!["12h 9 x".to_string()],
        "{backend}: the second generation reads the file the first one wrote, and its change of the new field is in use"
    );

    let log = shell.call("fake.log", json!({"service": "fs"}));
    assert_eq!(log.as_array().map(Vec::len), Some(2), "{backend}: the two changes are in the fake log: {log}");
    let last = log[1]["WriteFile"]["text"].as_str().unwrap_or_default();
    assert!(last.contains("\"label\": \"x\"") && last.contains("\"toast\": 9"), "{backend}: the file has both: {last}");
}

/// A program whose `main` writes `label/label.kl` to `two` before it opens its bar. The program is compiled from the
/// file as it was before `main` ran, and the bar starts the project watch after `main`: the write is a save the watch
/// does not see.
fn gap_program(dir: &Path) -> String {
    format!(
        r#"import "kachel/shell"
import "std/fs"
import "label"

pub fn main()
  fs.write("{dir}/label/label.kl", "pub fn text()\n  \"two\"\nend\n", fn(r) end)
  shell.bar({{output = "HEADLESS-1", anchor = Top, height = 30px}}, Text {{ text = label.text() }})
end
"#,
        dir = dir.display()
    )
}

/// A save made after the compile and before the project watch starts is reloaded: the watch reports the file that
/// differs from the text the program was compiled from (#265). Without it the shell would run the old text until the
/// next edit.
fn a_save_between_the_compile_and_the_watch_is_reloaded(backend: &str) {
    let dir = scratch("gap", backend);
    fs::create_dir_all(dir.join("label")).expect("the package directory is made");
    fs::write(dir.join("label").join("label.kl"), "pub fn text()\n  \"one\"\nend\n").expect("the label is written");
    let shell = Shell::start(&dir, &gap_program(&dir), backend);
    assert_eq!(shell.texts(), vec!["one".to_string()], "the first generation runs the text it was compiled from");

    // The save of `main` is seen by the watch only as the start of the reload: nothing is written by the test.
    shell.reload();
    assert_eq!(shell.status()["generation"], 2, "the reload ran");
    assert_eq!(shell.texts(), vec!["two".to_string()], "the second generation runs the saved text");
}

/// A reload from a program the JIT compiles to one it refuses keeps the state: the generation runs on the interpreter, and
/// its W0011 warning is printed (ADR 0059, point 2). The state of a generation is carried across the engine switch.
#[test]
fn a_reload_from_the_jit_to_the_interpreter_keeps_the_state() {
    let dir = scratch("switch_to_interp", "default");
    let shell = Shell::start(&dir, &state_bar("", "state count = 0", "one"), "default");
    assert_eq!(shell.w0011_count(), 0, "the JIT compiles the first generation");
    shell.call("state.set", json!({"path": "Bar/Counter", "name": "count", "value": 2}));

    shell.reload_after(&refused_state_bar("state count = 0", "two"));

    assert_eq!(shell.texts(), vec!["counter".to_string(), "two".to_string()], "the edit is shown");
    assert_eq!(shell.state("Bar/Counter", "count"), json!(2), "the state is kept across the switch to the interpreter");
    // The change to the JIT is asked for in the background (ADR 0110, #282): its refusal, W0011, is printed when it fails.
    shell.wait_for(|| shell.backend_change() == "failed", "the change of the refused generation fails");
    assert_eq!(shell.w0011_count(), 1, "the interpreter runs the refused generation");
}

/// The reverse: a reload from a refused program to one the JIT compiles keeps the state (ADR 0059, point 2).
#[test]
fn a_reload_from_the_interpreter_to_the_jit_keeps_the_state() {
    let dir = scratch("switch_to_jit", "default");
    let shell = Shell::start(&dir, &refused_state_bar("state count = 0", "one"), "default");
    // The change to the JIT runs in the background (ADR 0110): its refusal, W0011, is printed when it fails.
    shell.wait_for(|| shell.backend_change() == "failed", "the change of the refused first generation fails");
    assert_eq!(shell.w0011_count(), 1, "the interpreter runs the refused first generation");
    shell.call("state.set", json!({"path": "Bar/Counter", "name": "count", "value": 2}));

    shell.reload_after(&state_bar("", "state count = 0", "two"));

    assert_eq!(shell.texts(), vec!["counter".to_string(), "two".to_string()], "the edit is shown");
    assert_eq!(shell.state("Bar/Counter", "count"), json!(2), "the state is kept across the switch to the JIT");
    shell.wait_for(|| shell.backend_change() == "done", "the second generation changes to the JIT");
    assert_eq!(shell.w0011_count(), 1, "the JIT compiles the second generation: no new warning");
}

/// The program of a bar whose text is read every 10 ms: a timer is always due, so the shell is never idle (#122).
fn looping_bar() -> String {
    bar(
        "import \"std/time\"\n\ncomponent Bar()\n  Text { text = time.format(time.now(10ms), \"%3f\") }\nend\n",
        "Bar {}",
    )
}

/// `reload` followed at once by `tree`, through `kachel inspect`, 20 times in a row (#122): the socket answers across the gap
/// of each reload, and each tree is the generation after the reload.
fn reload_then_tree_answers_across_the_gap(backend: &str) {
    let dir = scratch("reload-tree", backend);
    let shell = Shell::start(&dir, &text_bar("one"), backend);
    for n in 0..20u64 {
        let reloaded = inspect_cli(&shell.socket, &["--json", "reload"]);
        assert!(reloaded.status.success(), "{backend}: reload {n}: {}", stderr_of(&reloaded));
        let tree = inspect_cli(&shell.socket, &["--json", "tree"]);
        assert!(tree.status.success(), "{backend}: tree after reload {n}: {}", stderr_of(&tree));
        let tree: Json = serde_json::from_slice(&tree.stdout).expect("the tree is JSON");
        assert_eq!(tree["generation"], n + 2, "{backend}: the tree of reload {n}: {tree}");
        assert!(
            tree["surfaces"]["bar-HEADLESS-1"]["root"].is_object(),
            "{backend}: no first frame yet, reload {n}: {tree}"
        );
    }
}

/// A `wait` parked on the real clock while the file change reloads the program to one without its timer (#122): the wait
/// goes on in the new generation and answers with `waited`.
fn a_parked_wait_answers_in_the_generation_after_a_reload(backend: &str) {
    let dir = scratch("wait-reload", backend);
    let shell = Shell::start_real_clock(&dir, &looping_bar(), backend);
    let socket = shell.socket.clone();
    let parked = std::thread::spawn(move || inspect_cli(&socket, &["--json", "wait", "timeout=20000"]));
    std::thread::sleep(Duration::from_millis(500));
    shell.edit(&text_bar("calm"));

    let waited = parked.join().expect("the parked wait returns");
    assert!(waited.status.success(), "{backend}: the wait answers: {}", stderr_of(&waited));
    let answer: Json = serde_json::from_slice(&waited.stdout).expect("the answer is JSON");
    assert!(answer["waited"].as_u64().is_some(), "{backend}: {answer}");
    assert_eq!(shell.status()["generation"], 2, "{backend}: the reload ran");
}

/// Requests sent in one burst behind a `reload` are answered by the new generation, with its surfaces (#122).
fn requests_behind_a_reload_are_answered_by_the_new_generation(backend: &str) {
    let dir = scratch("reload-burst", backend);
    let shell = Shell::start(&dir, &text_bar("one"), backend);
    shell.edit(&text_bar("two"));
    let send = |method: &str| {
        let mut stream = UnixStream::connect(&shell.socket).expect("the socket is open");
        stream.set_read_timeout(Some(Duration::from_secs(20))).expect("a read timeout");
        writeln!(stream, "{}", json!({"jsonrpc": "2.0", "id": 1, "method": method})).expect("the request is sent");
        stream
    };
    let reload = send("reload");
    let trees: Vec<UnixStream> = (0..5).map(|_| send("tree")).collect();
    let answer = |stream: UnixStream| -> Json {
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).expect("the shell answers");
        serde_json::from_str(&line).expect("the answer is JSON")
    };
    assert_eq!(answer(reload)["result"]["generation"], 2, "{backend}");
    for tree in trees {
        let tree = answer(tree);
        assert_eq!(tree["result"]["generation"], 2, "{backend}: {tree}");
        let mut texts = Vec::new();
        collect_texts(&tree["result"]["surfaces"]["bar-HEADLESS-1"]["root"], &mut texts);
        assert_eq!(texts, ["two"], "{backend}: {tree}");
    }
}

/// A shell that offers `bump` (ADR 0111): it adds to its count and answers the count with `label`. The count is a state of
/// the program, so a reload that does not change its type keeps it.
fn offer_program(label: &str) -> String {
    let source = "import \"kachel/shell\"\nimport \"kachel/calls\"\n\nstate count = 0\n\nfn bump(): string\n  count += 1\n  \"LABEL {count}\"\nend\n\ncomponent Bar()\n  Text { id = \"count\", text = \"count {count}\" }\nend\n\npub fn main()\n  calls.offer(\"kachel\", \"bump\", bump)\n  shell.bar({output = \"HEADLESS-1\", anchor = Top, height = 40px}, Bar {})\nend\n";
    source.replace("LABEL", label)
}

/// A request on a new connection, sent at once: the connection is returned, to read the answer from.
fn send_request(socket: &Path, method: &str, params: Json) -> UnixStream {
    let mut stream = UnixStream::connect(socket).expect("the socket is open");
    stream.set_read_timeout(Some(Duration::from_secs(20))).expect("a read timeout");
    writeln!(stream, "{}", json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
        .expect("the request is sent");
    stream
}

/// The answer that the shell sends on a connection, as JSON.
fn answer_of(stream: UnixStream) -> Json {
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).expect("the shell answers");
    serde_json::from_str(&line).expect("the answer is JSON")
}

/// A `call` sent behind a reload is answered by the new generation, with the function of the new program (ADR 0111, #122).
fn a_call_behind_a_reload_is_answered_by_the_new_generation(backend: &str) {
    let dir = scratch("call-reload", backend);
    let shell = Shell::start(&dir, &offer_program("one"), backend);
    shell.edit(&offer_program("two"));
    let reload = send_request(&shell.socket, "reload", json!({}));
    let call = send_request(&shell.socket, "call", json!({"target": "kachel", "name": "bump", "args": []}));
    assert_eq!(answer_of(reload)["result"]["generation"], 2, "{backend}");
    let answered = answer_of(call);
    assert_eq!(answered["result"]["result"], json!("two 1"), "{backend}: the new function answers: {answered}");
}

/// A `call` whose caller has closed its connection is not run, also when it waits behind a reload: the count of the new
/// generation is the one of the old one (ADR 0111).
fn a_call_whose_caller_has_closed_is_not_run_after_a_reload(backend: &str) {
    let dir = scratch("call-closed", backend);
    let shell = Shell::start(&dir, &offer_program("one"), backend);
    shell.edit(&offer_program("two"));
    let reload = send_request(&shell.socket, "reload", json!({}));
    drop(send_request(&shell.socket, "call", json!({"target": "kachel", "name": "bump", "args": []})));
    assert_eq!(answer_of(reload)["result"]["generation"], 2, "{backend}");
    let found = shell.call("find", json!({"surface": "bar-HEADLESS-1", "id": "count"}));
    assert_eq!(found["matches"][0]["text"], json!("count 0"), "{backend}: the call of a closed caller did not run");
}

/// A run that ends in the generation after a reload (its `main` panics) removes the socket file it took over (#122).
fn the_socket_file_is_removed_when_the_run_ends_after_a_reload(backend: &str) {
    let dir = scratch("reload-end", backend);
    let mut shell = Shell::start(&dir, &text_bar("one"), backend);
    shell.edit("pub fn main()\n  panic(\"the end\")\nend\n");
    let _ = rpc(&shell.socket, "reload", json!({}));
    let deadline = Instant::now() + Duration::from_secs(20);
    while shell.child.try_wait().expect("the shell is waited for").is_none() {
        assert!(Instant::now() < deadline, "{backend}: the run did not end within 20 s");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!shell.socket.exists(), "{backend}: the socket file is left behind");
}

/// A reload to a program without a surface keeps the run and its socket, so the next edit brings the bar back (#122).
fn a_reload_to_no_surface_keeps_the_socket(backend: &str) {
    let dir = scratch("reload-empty", backend);
    let shell = Shell::start(&dir, &text_bar("one"), backend);
    shell.edit("pub fn main()\nend\n");
    assert_eq!(shell.call("reload", json!({}))["generation"], 2, "{backend}");
    assert_eq!(shell.call("tree", json!({}))["surfaces"], json!({}), "{backend}: no surface is open");
    shell.edit(&text_bar("back"));
    assert_eq!(shell.call("reload", json!({}))["generation"], 3, "{backend}");
    assert_eq!(shell.texts(), ["back"], "{backend}");
}

/// A bar with a counter and a text in the project's font `Kachel Mono` (M7-13): the program uses `font`, so `fonts/` is
/// watched.
fn font_bar() -> String {
    bar(
        "component Counter()\n  state count = 0\n  Text { text = \"counter\" }\nend\n\n\
         component Bar()\n  Column {\n    Counter {},\n    Text { id = \"mono\", text = \"mono\", font = \"Kachel Mono\" },\n  }\nend\n",
        "Bar {}",
    )
}

/// The test fonts of the golden suite (`scripts/make-test-font.sh`), by file name.
fn test_font(file: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/render/fonts/fonts").join(file)
}

/// M7-13: a font file of `fonts/` that is written, made or removed is a reload when the program uses `font`, as a
/// shader file is: a new generation, the state kept. A removed family is a warning of the check, not a failure.
fn a_font_file_change_reloads_when_the_program_uses_font(backend: &str) {
    let dir = scratch("font_reload", backend);
    fs::create_dir_all(dir.join("fonts")).expect("the fonts directory is made");
    fs::copy(test_font("KachelMono-Regular.ttf"), dir.join("fonts/Mono.ttf")).expect("the font is written");
    let shell = Shell::start(&dir, &font_bar(), backend);
    shell.call("state.set", json!({"path": "Bar/Counter", "name": "count", "value": 2}));

    fs::copy(test_font("KachelMono-Bold.ttf"), dir.join("fonts/Mono.ttf")).expect("the font is edited");
    assert_eq!(shell.reload()["generation"], 2, "{backend}: the edit of the font reloads");
    assert_eq!(shell.state("Bar/Counter", "count"), json!(2), "{backend}: the state is kept");

    fs::remove_file(dir.join("fonts/Mono.ttf")).expect("the font is removed");
    assert_eq!(shell.reload()["generation"], 3, "{backend}: a removed font file reloads");
    assert_eq!(shell.status()["ok"], true, "{backend}: an unknown family is a warning, not a failure");
    assert_eq!(shell.state("Bar/Counter", "count"), json!(2), "{backend}: the state is kept again");
}

/// M7-13: a program without `font` reads nothing in `fonts/`, so a font file that changes there is no reload.
fn a_font_file_change_is_no_reload_without_font(backend: &str) {
    let dir = scratch("font_no_use", backend);
    fs::create_dir_all(dir.join("fonts")).expect("the fonts directory is made");
    let shell = Shell::start(&dir, &text_bar("plain"), backend);
    fs::copy(test_font("KachelMono-Regular.ttf"), dir.join("fonts/Mono.ttf")).expect("the font is written");
    std::thread::sleep(Duration::from_millis(300));
    let status = shell.status();
    assert_eq!(status["pending"], false, "{backend}: nothing is pending: {status}");
    assert_eq!(status["generation"], 1, "{backend}: no reload ran: {status}");
}

/// A bar with two buttons that call the fake D-Bus of `dbus.json` (ADR 0102): `hang` calls `Hang` with a limit of 3 s
/// and writes its answer to `label` after `hang_label`; `quick` calls `Quick` and writes its answer after `quick_label`.
/// The label shows `text` and then the answer.
fn dbus_bar(text: &str, hang_label: &str, quick_label: &str) -> String {
    const PROGRAM: &str = r#"import "kachel/shell"
import "kachel/dbus"

fn text_of(t: Option[string]): string
  match t
    Some(s) => s
    None => "none"
  end
end

fn show(r: Result[[dbus.Value], dbus.Error]): string
  match r
    Ok(values) => text_of(dbus.as_string(values[0]))
    Err(error) => error.name
  end
end

fn target(): dbus.Target
  {bus = dbus.Session, service = "org.example.A", path = "/org/example/A", interface = "org.example.Iface"}
end

component Bar()
  state label = "TEXT"
  Column { align = Stretch,
    Row { height = 60px,
      Box {
        id = "hang", width = 300px, height = 40px, padding = 8px, paint = [Fill(#334155ff)],
        on_click = fn()
          dbus.call_within(target(), "Hang", [], 3s, fn(r) label = "HANG {show(r)}" end)
        end,
        Text { text = "hang" },
      },
    },
    Row { height = 60px,
      Box {
        id = "quick", width = 300px, height = 40px, padding = 8px, paint = [Fill(#334155ff)],
        on_click = fn()
          dbus.call(target(), "Quick", [], fn(r) label = "QUICK {show(r)}" end)
        end,
        Text { text = "quick" },
      },
    },
    Text { text = label },
  }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 240px}, Bar {})
end
"#;
    PROGRAM.replace("TEXT", text).replace("HANG", hang_label).replace("QUICK", quick_label)
}

/// A call open at a reload is never answered by the old generation (ADR 0053, ADR 0102, point 3 of the work order): the
/// hang of the old program would write `old` when its limit passes, but the reload ends its call. A call of the new
/// program gets its own answer.
fn a_call_open_at_a_reload_is_never_answered_by_the_old_generation(backend: &str) {
    let dir = scratch("dbus_reload", backend);
    let fake = r#"{"services": {"org.example.A": {"objects": {"/org/example/A": {"org.example.Iface": {"methods": {
        "Hang": {"hangs": true}, "Quick": {"answer": [{"Str": "Quick"}]}}}}}}}}"#;
    fs::write(dir.join("dbus.json"), fake).expect("the fake is written");
    let shell = Shell::start_with(&dir, &dbus_bar("first", "old", "first"), backend, &["--fake", "dbus=dbus.json"]);
    let click = |x: &str, y: &str| {
        for action in ["move", "down", "up"] {
            let at = format!("x={x}");
            let y = format!("y={y}");
            let args = ["pointer", "surface=bar-HEADLESS-1", &at, &y, &format!("action={action}")];
            let output = inspect_cli(&shell.socket, &args);
            assert!(output.status.success(), "{backend}: the pointer: {}", stderr_of(&output));
        }
    };
    click("40", "30");
    shell.call("clock.advance", json!({"by": 0}));
    // The second generation: the same state, its own callbacks. The hang of the first is still open.
    shell.reload_after(&dbus_bar("second", "new-hang", "new"));
    click("40", "90");
    shell.call("clock.advance", json!({"by": 0}));
    assert!(
        shell.texts().contains(&"new Quick".to_string()),
        "{backend}: the new call is answered: {:?}",
        shell.texts()
    );
    // Past the limit of the first call (3 s): its callback must not run.
    shell.call("clock.advance", json!({"by": 5000}));
    let texts = shell.texts();
    assert!(texts.iter().all(|t| !t.starts_with("old")), "{backend}: the old callback ran: {texts:?}");
}

/// The program of the programs test: a text with the names of `kachel/apps` (#285), sorted as the list is.
fn apps_names_bar(comment: &str) -> String {
    format!(
        "{comment}import \"kachel/shell\"\nimport \"kachel/apps\"\nimport \"std/array\"\n\n\
         fn names(xs: [apps.App]): string\n  array.fold(xs, \"\", fn(acc, a) if acc == \"\" then a.name else \"{{acc}},{{a.name}}\" end end)\nend\n\n\
         derived shown: [apps.App] = apps.list()\n\n\
         component Bar()\n  Text {{ text = names(shown) }}\nend\n\n\
         pub fn main()\n  shell.bar({{output = \"HEADLESS-1\", anchor = Top, height = 30px}}, Bar {{}})\nend\n"
    )
}

/// The programs follow their directories while the shell runs (#285, ADR 0112, point 4): a file that is added, changed, renamed
/// over and removed, a directory that appears later, and a link that points elsewhere are each shown; a reload keeps the list.
fn apps_follow_the_directories_and_keep_the_list_over_a_reload(backend: &str) {
    let dir = scratch("apps", backend);
    let app_dir = |sub: &str, name: &str, text: &str| {
        let path = dir.join(sub);
        fs::create_dir_all(&path).expect("a directory of programs");
        fs::write(path.join(name), format!("[Desktop Entry]\nType=Application\nName={text}\nExec=run-{text}\n"))
            .expect("a desktop file");
    };
    app_dir("apps", "one.desktop", "One");
    app_dir("versions/v1", "linked.desktop", "Linked");
    std::os::unix::fs::symlink(dir.join("versions/v1"), dir.join("current")).expect("a link to the first version");
    let dirs = format!(
        "{}:{}:{}",
        dir.join("apps").display(),
        dir.join("late/applications").display(),
        dir.join("current").display()
    );
    let shell = Shell::start_env(&dir, &apps_names_bar(""), backend, &[], true, &[("KACHEL_APP_DIRS", &dirs)]);
    shell.wait_for(|| shell.texts() == vec!["Linked,One".to_string()], "the first list is shown");

    app_dir("apps", "two.desktop", "Two");
    shell.wait_for(|| shell.texts() == vec!["Linked,One,Two".to_string()], "an added file is shown");

    app_dir("apps", "one.desktop", "Uno");
    shell.wait_for(|| shell.texts() == vec!["Linked,Two,Uno".to_string()], "a changed file is shown");

    // A new file written under another name, then renamed over `two.desktop`: the rename is what counts.
    fs::write(dir.join("apps/tmp.part"), "[Desktop Entry]\nType=Application\nName=Dos\nExec=dos\n")
        .expect("a temporary file");
    fs::rename(dir.join("apps/tmp.part"), dir.join("apps/two.desktop")).expect("the rename over the file");
    shell.wait_for(|| shell.texts() == vec!["Dos,Linked,Uno".to_string()], "a file renamed over another is shown");

    fs::remove_file(dir.join("apps/two.desktop")).expect("the file is removed");
    shell.wait_for(|| shell.texts() == vec!["Linked,Uno".to_string()], "a removed file is gone");

    // A directory of the variable that did not exist when the shell started.
    app_dir("late/applications", "late.desktop", "Late");
    shell.wait_for(|| shell.texts() == vec!["Late,Linked,Uno".to_string()], "a directory that appears later is read");

    // The link now points to another version: its programs are the list, and the first version's are gone.
    fs::remove_file(dir.join("current")).expect("the link is removed");
    app_dir("versions/v2", "second.desktop", "Second");
    std::os::unix::fs::symlink(dir.join("versions/v2"), dir.join("current")).expect("the link to the second version");
    shell.wait_for(|| shell.texts() == vec!["Late,Second,Uno".to_string()], "a changed link is followed");

    // A reload keeps the list: the new generation has it before its own reading ends, and the text is still there.
    shell.reload_after(&apps_names_bar("-- an edit that only adds a comment\n"));
    assert_eq!(shell.texts(), vec!["Late,Second,Uno".to_string()], "{backend}: the list is kept over the reload");
}

/// Each test runs on every mode of `BACKENDS` (ADR 0049), as `interp::NAME`, `jit::NAME` and `change::NAME`.
macro_rules! on_both_backends {
    ($($test:ident),* $(,)?) => {
        mod interp {
            $( #[test] fn $test() { super::$test("interp") } )*
        }
        mod jit {
            $( #[test] fn $test() { super::$test("jit") } )*
        }
        mod change {
            $( #[test] fn $test() { super::$test("change") } )*
        }
    };
}

/// A bar of the root package and of the package `theme` (its file is `theme/theme.kl`): the text shows `label` and then
/// `expression`, which reads the package state.
fn package_bar(label: &str, expression: &str) -> String {
    format!(
        "import \"kachel/shell\"\nimport \"theme\"\n\n\
         component Bar()\n  Text {{ text = \"{label} {expression}\" }}\nend\n\n\
         pub fn main()\n  shell.bar({{output = \"HEADLESS-1\", anchor = Top, height = 30px}}, Bar {{}})\nend\n"
    )
}

/// Writes the package `theme` of a scratch directory: its file declares `declarations`.
fn write_theme(dir: &Path, declarations: &str) {
    fs::create_dir_all(dir.join("theme")).expect("the package directory is made");
    fs::write(dir.join("theme").join("theme.kl"), declarations).expect("the package is written");
}

/// A bar whose root package has the state `count` (of the initializer `init`) and a text that shows `label`, `count`, and
/// the `count` that `main` read when it ran.
fn root_state_bar(label: &str, init: &str) -> String {
    format!(
        "import \"kachel/shell\"\n\nstate count = {init}\n\n\
         component Bar({{seen}})\n  Text {{ text = \"{label} {{count}} {{seen}}\" }}\nend\n\n\
         pub fn main()\n  let seen = count\n  \
         shell.bar({{output = \"HEADLESS-1\", anchor = Top, height = 30px}}, Bar {{ seen }})\nend\n"
    )
}

/// The package state of `theme` is kept across an edit elsewhere, and a `derived` value of the package is computed from
/// the kept state (ADR 0090, ADR 0034 point 6).
fn a_package_state_survives_an_edit_elsewhere(backend: &str) {
    let dir = scratch("pkg_keeps", backend);
    write_theme(&dir, "pub state dark = true\npub derived name = if dark then \"dark\" else \"light\" end\n");
    let shell = Shell::start(&dir, &package_bar("one", "{theme.name}"), backend);
    shell.call("state.set", json!({"path": "theme", "name": "dark", "value": false}));

    shell.reload_after(&package_bar("two", "{theme.name}"));

    assert_eq!(shell.texts(), vec!["two light".to_string()], "the derived value is computed from the kept state");
    assert_eq!(shell.state("theme", "dark"), json!(false), "the package state is kept");
    assert_eq!(
        shell.call("state.get", json!({"path": "theme"}))["derived"]["name"],
        json!("light"),
        "the derived value of the package is read at its path"
    );
}

/// The package state starts over when its type changes, and again when the type is changed back: a value of the old
/// type is not taken for the new one (ADR 0034 point 6).
fn a_package_state_is_reset_when_its_type_changes_and_back(backend: &str) {
    let dir = scratch("pkg_type", backend);
    write_theme(&dir, "pub state level = 1\n");
    let shell = Shell::start(&dir, &package_bar("one", "{theme.level}"), backend);
    shell.call("state.set", json!({"path": "theme", "name": "level", "value": 5}));

    write_theme(&dir, "pub state level = \"one\"\n");
    shell.reload_after(&package_bar("two", "{theme.level}"));
    assert_eq!(shell.state("theme", "level"), json!("one"), "the new type starts from its initializer");

    write_theme(&dir, "pub state level = 1\n");
    shell.reload_after(&package_bar("three", "{theme.level}"));
    assert_eq!(shell.state("theme", "level"), json!(1), "the type changed back: the value starts again, it is not 5");
}

/// A package state that is renamed starts from its initializer: the name is part of its place (ADR 0034 point 6).
fn a_package_state_is_reset_when_it_is_renamed(backend: &str) {
    let dir = scratch("pkg_rename", backend);
    write_theme(&dir, "pub state level = 1\n");
    let shell = Shell::start(&dir, &package_bar("one", "{theme.level}"), backend);
    shell.call("state.set", json!({"path": "theme", "name": "level", "value": 5}));

    write_theme(&dir, "pub state power = 9\n");
    shell.reload_after(&package_bar("two", "{theme.power}"));

    assert_eq!(shell.state("theme", "power"), json!(9), "the renamed state starts from its initializer");
    assert_eq!(
        shell.call("state.get", json!({"path": "theme"}))["state"]["level"],
        Json::Null,
        "no state `level` is left"
    );
}

/// The state of the root package is kept too, and the component that reads it shows the kept value (ADR 0090).
fn a_root_package_state_survives_an_edit_and_its_readers_show_it(backend: &str) {
    let dir = scratch("pkg_root", backend);
    let shell = Shell::start(&dir, &root_state_bar("one", "0"), backend);
    shell.call("state.set", json!({"path": "main", "name": "count", "value": 4}));

    shell.reload_after(&root_state_bar("two", "0"));

    assert_eq!(shell.texts(), vec!["two 4 4".to_string()], "the reader and `main` see the kept value");
    assert_eq!(shell.state("main", "count"), json!(4), "the state of the root package is read at `main`");
}

/// `reload` checks the project at once, without the debounce (#122): the new generation is installed, and its tree shows the
/// edit. The answer is `reload.status` after the reload, with `ok` true.
fn reload_runs_at_once_without_the_debounce(backend: &str) {
    let dir = scratch("reload-now", backend);
    let shell = Shell::start(&dir, &text_bar("before"), backend);
    assert_eq!(shell.texts(), vec!["before".to_string()]);

    shell.edit(&text_bar("after"));
    let answer = shell.call("reload", json!({}));
    assert_eq!(answer["generation"], 2, "the reload ran: {answer}");
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(answer["ms"], Json::Null, "not measured yet: {answer}");
    assert!(shell.status()["ms"].as_u64().is_some(), "measured once the new generation runs");
    let again = shell.call("reload", json!({}));
    assert_eq!(again["ms"], Json::Null, "never the time of the reload before: {again}");
    shell.wait_for(|| shell.texts() == vec!["after".to_string()], "the new generation shows the edit");
}

/// `reload` of a project with an error keeps the running version and answers `ok` false with the diagnostics (#122).
fn reload_with_an_error_keeps_the_version(backend: &str) {
    let dir = scratch("reload-error", backend);
    let shell = Shell::start(&dir, &text_bar("before"), backend);

    shell.edit(&text_bar("before").replace("text = \"before\"", "text = 1"));
    let answer = shell.call("reload", json!({}));
    assert_eq!(answer["ok"], false, "{answer}");
    assert_eq!(answer["generation"], 1, "the running version stays: {answer}");
    assert!(!answer["diagnostics"].as_array().expect("the diagnostics").is_empty(), "{answer}");
    assert_eq!(shell.texts(), vec!["before".to_string()], "the tree of the running version");
}

/// A shell that does not reload (`--no-reload`) refuses `reload` with an invalid request (#122).
fn reload_needs_a_reloading_shell(backend: &str) {
    let dir = scratch("reload-none", backend);
    let shell = Shell::start_with(&dir, &text_bar("one"), backend, &["--no-reload"]);
    let answer = rpc(&shell.socket, "reload", json!({})).expect("the shell answers");
    assert_eq!(answer["error"]["code"], -32600, "{answer}");
    assert_eq!(answer["error"]["message"], "this shell does not reload", "{answer}");
}

/// Picture of 2 x 2 pixels (`tests/golden/check/image_file/ok.png`), the other size of the picture tests (M7-12).
const OK_PICTURE: &[u8] =
    include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/check/image_file/ok.png"));

/// A JPEG of 48 x 32 pixels (`crates/kachel-image/tests/files/baseline.jpg`): a picture under a PNG name is read by its
/// content (M10, ADR 0091).
const BASELINE_JPEG: &[u8] =
    include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../kachel-image/tests/files/baseline.jpg"));

/// A bar with a counter and a box that shows the fixed picture `fixed.png` (a file the checker reads).
fn fixed_picture_bar() -> String {
    bar(
        "component Counter()\n  state count = 0\n  Text { text = \"counter\" }\nend\n\n\
         component Bar()\n  Column {\n    Counter {},\n    Box { id = \"pic\", width = 12px, height = 12px, \
         paint = [Image(\"fixed.png\")] },\n  }\nend\n",
        "Bar {}",
    )
}

/// A bar with a counter and a box whose picture is the file named by the state `file` of `Bar` (a computed path).
fn computed_picture_bar(file: &str) -> String {
    bar(
        &format!(
            "component Counter()\n  state count = 0\n  Text {{ text = \"counter\" }}\nend\n\n\
             component Bar()\n  state file = \"{file}\"\n  Column {{\n    Counter {{}},\n    Box {{ id = \"pic\", \
             width = 12px, height = 12px, paint = [Image(file)] }},\n  }}\nend\n"
        ),
        "Bar {}",
    )
}

/// B1: an edit of a fixed picture is a reload, as an edit of a shader file is (#173): a new generation, and the state
/// is kept.
fn a_fixed_picture_edit_reloads_and_keeps_the_state(backend: &str) {
    let dir = scratch("fixed_edit", backend);
    fs::write(dir.join("fixed.png"), EXAMPLE_PILL).expect("the picture is written");
    let shell = Shell::start(&dir, &fixed_picture_bar(), backend);
    shell.call("state.set", json!({"path": "Bar/Counter", "name": "count", "value": 2}));
    assert_eq!(shell.picture(), Some(("ready".to_string(), (12.0, 12.0))), "the fixed picture is ready");

    fs::write(dir.join("fixed.png"), OK_PICTURE).expect("the picture is edited");
    shell.reload();
    assert_eq!(shell.status()["generation"], 2, "the reload ran");
    assert_eq!(shell.state("Bar/Counter", "count"), json!(2), "the state is kept");
    assert_eq!(shell.picture(), Some(("ready".to_string(), (2.0, 2.0))), "the new picture is shown");
}

/// B1: a fixed picture that is broken is a failed check (E0336): the running look stays and the reason is reported; the
/// good version after it is taken.
fn a_broken_fixed_picture_keeps_the_old_look_and_the_good_one_is_taken(backend: &str) {
    let dir = scratch("fixed_broken", backend);
    fs::write(dir.join("fixed.png"), EXAMPLE_PILL).expect("the picture is written");
    let shell = Shell::start(&dir, &fixed_picture_bar(), backend);

    fs::write(dir.join("fixed.png"), b"not a picture").expect("the broken picture is written");
    shell.wait_for(|| shell.status()["pending"] == true, "the edit is seen");
    shell.call("clock.advance", json!({"by": 100}));
    shell.wait_for(|| shell.status()["ok"] == false, "the check reports the picture");
    let status = shell.status();
    assert_eq!(status["generation"], 1, "the running version stays: {status}");
    assert_eq!(status["diagnostics"][0]["code"], "E0336", "{status}");
    assert_eq!(shell.picture(), Some(("ready".to_string(), (12.0, 12.0))), "the old picture stays");

    fs::write(dir.join("fixed.png"), OK_PICTURE).expect("the good picture is written");
    shell.reload();
    assert_eq!(shell.status()["generation"], 2, "the good version is taken");
    assert_eq!(shell.picture(), Some(("ready".to_string(), (2.0, 2.0))), "the good picture is shown");
}

/// B2: an edit of a computed picture is read again by the worker, without a reload: the old picture stays until the new
/// one is ready, and it is never `loading` in between.
fn a_changed_computed_picture_is_read_again_without_a_reload(backend: &str) {
    let dir = scratch("computed_edit", backend);
    fs::write(dir.join("pic.png"), EXAMPLE_PILL).expect("the picture is written");
    let shell = Shell::start(&dir, &computed_picture_bar("pic.png"), backend);
    shell.wait_for(|| shell.picture() == Some(("ready".to_string(), (12.0, 12.0))), "the picture is ready");

    fs::write(dir.join("pic.png"), OK_PICTURE).expect("the picture is edited");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let picture = shell.picture().expect("the picture is shown");
        assert_ne!(picture.0, "loading", "{backend}: the old picture stays until the new one is ready");
        if picture == ("ready".to_string(), (2.0, 2.0)) {
            break;
        }
        assert!(Instant::now() < deadline, "{backend}: the new picture is shown");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(shell.status()["generation"], 1, "no reload ran");
}

/// B2: a computed picture outside the project is read again too: its directory is watched while the picture is shown.
fn a_changed_computed_picture_outside_the_project_is_read_again(backend: &str) {
    let dir = scratch("computed_outside", backend);
    let outside = dir.with_extension("outside");
    let _ = fs::remove_dir_all(&outside);
    fs::create_dir_all(&outside).expect("a directory outside the project");
    let file = outside.join("pic.png");
    fs::write(&file, EXAMPLE_PILL).expect("the picture is written");
    let shell = Shell::start(&dir, &computed_picture_bar(&file.display().to_string()), backend);
    shell.wait_for(|| shell.picture() == Some(("ready".to_string(), (12.0, 12.0))), "the picture is ready");

    fs::write(&file, OK_PICTURE).expect("the picture is edited");
    shell.wait_for(|| shell.picture() == Some(("ready".to_string(), (2.0, 2.0))), "the new picture is shown");
    assert_eq!(shell.status()["generation"], 1, "no reload ran");
    fs::remove_dir_all(&outside).expect("the directory outside is removed");
}

/// A computed picture in a hidden directory of the project is read again too: the project watch leaves hidden
/// directories out, so its directory is watched while the picture is shown.
fn a_changed_computed_picture_in_a_hidden_directory_is_read_again(backend: &str) {
    let dir = scratch("computed_hidden", backend);
    fs::create_dir_all(dir.join(".cache")).expect("a hidden directory");
    fs::write(dir.join(".cache/pic.png"), EXAMPLE_PILL).expect("the picture is written");
    let shell = Shell::start(&dir, &computed_picture_bar(".cache/pic.png"), backend);
    shell.wait_for(|| shell.picture() == Some(("ready".to_string(), (12.0, 12.0))), "the picture is ready");

    fs::write(dir.join(".cache/pic.png"), OK_PICTURE).expect("the picture is edited");
    shell.wait_for(|| shell.picture() == Some(("ready".to_string(), (2.0, 2.0))), "the new picture is shown");
    assert_eq!(shell.status()["generation"], 1, "no reload ran");
}

/// B2: a computed picture whose file is missing fails, and is read again when the file appears.
fn a_computed_picture_that_is_missing_is_read_when_the_file_appears(backend: &str) {
    let dir = scratch("computed_late", backend);
    let shell = Shell::start(&dir, &computed_picture_bar("late.png"), backend);
    shell.wait_for(|| shell.picture().is_some_and(|p| p.0 == "failed"), "the missing picture fails");
    assert_eq!(shell.w0017_count(), 1, "the failure is reported once");

    fs::write(dir.join("late.png"), EXAMPLE_PILL).expect("the file appears");
    shell.wait_for(|| shell.picture() == Some(("ready".to_string(), (12.0, 12.0))), "the picture is read");
    assert_eq!(shell.status()["generation"], 1, "no reload ran");
}

/// B2: a computed picture that is broken fails once for each change of its file, and the good version after it is
/// shown.
fn a_broken_computed_picture_fails_once_per_change_and_the_good_one_is_taken(backend: &str) {
    let dir = scratch("computed_broken", backend);
    fs::write(dir.join("pic.png"), EXAMPLE_PILL).expect("the picture is written");
    let shell = Shell::start(&dir, &computed_picture_bar("pic.png"), backend);
    shell.wait_for(|| shell.picture() == Some(("ready".to_string(), (12.0, 12.0))), "the picture is ready");

    fs::write(dir.join("pic.png"), b"not a picture").expect("the broken picture is written");
    shell.wait_for(|| shell.picture().is_some_and(|p| p.0 == "failed"), "the broken picture fails");
    assert_eq!(shell.w0017_count(), 1, "the first change fails once");

    fs::write(dir.join("pic.png"), b"still not a picture").expect("the picture is changed again");
    shell.wait_for(|| shell.w0017_count() == 2, "the next change fails once more");

    fs::write(dir.join("pic.png"), OK_PICTURE).expect("the good picture is written");
    shell.wait_for(|| shell.picture() == Some(("ready".to_string(), (2.0, 2.0))), "the good picture is shown");
    assert_eq!(shell.status()["generation"], 1, "no reload ran");
}

/// M10: a computed picture whose PNG file is replaced by a JPEG under the same name shows the JPEG at its size, with no
/// reload (ADR 0091).
fn a_computed_png_replaced_by_a_jpeg_under_the_same_name_shows_the_jpeg(backend: &str) {
    let dir = scratch("computed_jpeg", backend);
    fs::write(dir.join("pic.png"), EXAMPLE_PILL).expect("the picture is written");
    let shell = Shell::start(&dir, &computed_picture_bar("pic.png"), backend);
    shell.wait_for(|| shell.picture() == Some(("ready".to_string(), (12.0, 12.0))), "the picture is ready");

    fs::write(dir.join("pic.png"), BASELINE_JPEG).expect("the JPEG is written under the PNG name");
    shell.wait_for(|| shell.picture() == Some(("ready".to_string(), (48.0, 32.0))), "the JPEG is shown");
    assert_eq!(shell.status()["generation"], 1, "no reload ran");
}

/// B3: a computed picture that is still shown is kept over a new generation: the new generation shows it ready at once.
fn a_computed_picture_is_kept_over_a_source_reload(backend: &str) {
    let dir = scratch("computed_kept", backend);
    fs::write(dir.join("pic.png"), EXAMPLE_PILL).expect("the picture is written");
    let shell = Shell::start(&dir, &computed_picture_bar("pic.png"), backend);
    shell.wait_for(|| shell.picture() == Some(("ready".to_string(), (12.0, 12.0))), "the picture is ready");

    shell.reload_after(&computed_picture_bar("pic.png").replace("Counter {}", "Counter {}, Text { text = \"more\" }"));
    assert_eq!(shell.status()["generation"], 2, "the reload ran");
    assert_eq!(
        shell.picture(),
        Some(("ready".to_string(), (12.0, 12.0))),
        "the picture is ready in the new generation"
    );
}

/// M7-12: `--no-reload` turns off the reload of the fixed pictures and the re-read of the computed ones.
fn no_reload_turns_the_pictures_off(backend: &str) {
    let dir = scratch("no_reload_pictures", backend);
    fs::write(dir.join("pic.png"), EXAMPLE_PILL).expect("the picture is written");
    fs::write(dir.join("fixed.png"), EXAMPLE_PILL).expect("the fixed picture is written");
    let shell = Shell::start_with(&dir, &computed_picture_bar("pic.png"), backend, &["--no-reload"]);
    shell.wait_for(|| shell.picture() == Some(("ready".to_string(), (12.0, 12.0))), "the picture is ready");

    fs::write(dir.join("pic.png"), OK_PICTURE).expect("the picture is edited");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(shell.picture(), Some(("ready".to_string(), (12.0, 12.0))), "the picture is not read again");
    assert_eq!(shell.status()["pending"], false, "no change is seen");
    assert_eq!(shell.status()["generation"], 1);
}

/// The program of a change test: `main` registers a handler that writes `seen` and counts the calls in `calls`, and a bar
/// that shows both. `tag` names the version, so that the handler of which one ran is in the text.
fn change_bar(tag: &str) -> String {
    format!(
        "import \"kachel/shell\"\n\n\
         state level = 0\nstate seen = \"none\"\nstate calls = 0\n\n\
         component Bar()\n  Text {{ text = \"{{seen}} {{calls}}\" }}\nend\n\n\
         pub fn main()\n  shell.on_change(fn() level end, fn(v)\n    seen = \"{tag} {{v}}\"\n    calls = calls + 1\n  end)\n  \
         shell.bar({{output = \"HEADLESS-1\", anchor = Top, height = 30px}}, Bar {{}})\nend\n"
    )
}

/// The program of a click test: the bar's text is clicked, and the click writes `level`, which `main`'s handler reads.
fn click_bar() -> String {
    "import \"kachel/shell\"\n\n\
     state level = 0\nstate seen = \"none\"\nstate calls = 0\n\n\
     component Bar()\n  Text { text = \"press {level} {seen} {calls}\", on_click = fn() level = level + 1 end }\nend\n\n\
     pub fn main()\n  shell.on_change(fn() level end, fn(v)\n    seen = \"{v}\"\n    calls = calls + 1\n  end)\n  \
     shell.bar({output = \"HEADLESS-1\", anchor = Top, height = 30px}, Bar {})\nend\n"
        .to_string()
}

/// A click whose handler writes a state runs the handler of `shell.on_change` once for it, in the same shell (ADR 0098).
/// After that the shell is idle: the clock moves on and no frame is presented.
fn a_click_that_writes_a_state_runs_the_change_handler_once(backend: &str) {
    let dir = scratch("on_change_click", backend);
    let shell = Shell::start(&dir, &click_bar(), backend);
    assert_eq!(shell.texts(), vec!["press 0 none 0".to_string()], "no change at the start");

    shell.call("click", json!({"surface": "bar-HEADLESS-1", "x": 2, "y": 2}));
    shell.wait_for(|| shell.texts() == vec!["press 1 1 1".to_string()], "the handler runs after the first click");
    shell.call("click", json!({"surface": "bar-HEADLESS-1", "x": 2, "y": 2}));
    shell.wait_for(|| shell.texts() == vec!["press 2 2 2".to_string()], "the handler runs after the second click");

    let frames = shell.frames();
    shell.call("clock.advance", json!({"by": 5000}));
    assert_eq!(shell.texts(), vec!["press 2 2 2".to_string()], "nothing runs while the bar is idle");
    assert_eq!(shell.frames(), frames, "an idle bar presents no frame");
}

/// A reload starts `main` again, so its `shell.on_change` call is the new one (ADR 0098): after the reload a change runs the
/// new handler once, and the old one not. The states are kept by the reload (ADR 0090), so the count goes on from 1.
fn a_change_after_a_reload_runs_the_new_handler_once(backend: &str) {
    let dir = scratch("on_change_reload", backend);
    let shell = Shell::start(&dir, &change_bar("one"), backend);
    assert_eq!(shell.texts(), vec!["none 0".to_string()], "no change at the start");

    shell.call("state.set", json!({"path": "main", "name": "level", "value": 1}));
    shell.wait_for(|| shell.texts() == vec!["one 1 1".to_string()], "the old handler runs once");

    shell.reload_after(&change_bar("two"));
    assert_eq!(shell.texts(), vec!["one 1 1".to_string()], "the reload keeps the states and calls nothing");

    shell.call("state.set", json!({"path": "main", "name": "level", "value": 2}));
    shell.wait_for(|| shell.texts() == vec!["two 2 2".to_string()], "the new handler runs once");
    assert_eq!(shell.state("main", "calls"), json!(2), "one call of the new handler, none of the old one");
}

/// The fake brightness of the test (ADR 0114): the intel display is at 400 of 1000, and a scripted event at 2000 ms sets it to
/// 700 (the event waits across the reload).
const BRIGHTNESS_FAKE: &str = r#"{
  "displays": [{"name": "intel_backlight", "brightness": 400, "max": 1000}],
  "events": [{"after_ms": 2000, "displays": [{"name": "intel_backlight", "brightness": 700, "max": 1000}]}]
}"#;

/// A bar of `kachel/brightness` sets (ADR 0114): a click sets the intel display to 0.45, and the text shows the level that is
/// read right after it, and the answer of the set.
const BRIGHTNESS_BAR: &str = r#"import "kachel/shell"
import "kachel/brightness"

component Bar()
  state last = "-"
  Column {
    Box {
      id = "up", width = 300px, height = 30px,
      on_click = fn()
        brightness.set("intel_backlight", 0.45, fn(r) last = answer(r) end)
      end,
      Text { id = "up_label", text = "up {last}" },
    },
    Text { text = level_text() },
  }
end

fn answer(r: Result[(), brightness.Problem]): string
  match r
    Ok(_) => "ok"
    Err(reason) => reason.text
  end
end

fn level_text(): string
  match brightness.display()
    Some(d) => "level {d.value}"
    None => "none"
  end
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 60px}, Bar {})
end
"#;

/// The state of `kachel/brightness` goes on across a reload (ADR 0114, ADR 0053): a level that a click set is kept by the new
/// generation, the event that waited at the reload arrives in it, and the fake log keeps the accepted set.
fn scripted_brightness_and_a_set_go_on_across_a_reload(backend: &str) {
    let dir = scratch("brightness_across", backend);
    fs::write(dir.join("brightness.json"), BRIGHTNESS_FAKE).expect("the fake brightness file is written");
    let shell = Shell::start_with(
        &dir,
        BRIGHTNESS_BAR,
        backend,
        &["--fake", "brightness=brightness.json", "--fake-log", "brightness.log"],
    );
    assert_eq!(shell.texts(), vec!["up -".to_string(), "level 0.4".to_string()], "the level starts at 0.4");

    click_id(&shell, "bar-HEADLESS-1", "up");
    shell.wait_for(|| shell.texts()[1] == "level 0.45", "the set shows its level at once");
    assert_eq!(shell.texts()[0], "up ok", "{backend}: the set is answered ok");

    shell.reload_after(&format!("{BRIGHTNESS_BAR}-- an edit\n"));
    assert_eq!(shell.status()["generation"], 2, "the reload ran");
    assert_eq!(shell.texts()[1], "level 0.45", "{backend}: the new generation keeps the level");

    shell.call("clock.advance", json!({"by": 2500}));
    shell.wait_for(|| shell.texts()[1] == "level 0.7", "the event that waited at the reload arrived");

    let log = shell.call("fake.log", json!({"service": "brightness"}));
    assert_eq!(
        log,
        json!([{"Brightness": {"name": "intel_backlight", "level": 450}}]),
        "{backend}: the set is in the fake log: {log}"
    );
}

/// The light of `kachel/keyboard` goes on across a reload (ADR 0121, ADR 0053): the light that is shown is kept by the new
/// generation, and a step of the fake that waited at the reload arrives in it.
const KEYBOARD_FAKE: &str = r#"{"caps_lock": false, "events": [{"after_ms": 3000, "caps_lock": true}]}"#;

/// A bar that shows the light of Caps Lock as `caps on`, `caps off` or `caps none`.
const KEYBOARD_BAR: &str = r#"import "kachel/shell"
import "kachel/keyboard"

fn show(light: Option[bool]): string
  match light
    Some(true) => "on"
    Some(false) => "off"
    None => "none"
  end
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 60px}, Column { Text { text = "caps {show(keyboard.caps_lock())}" } })
end
"#;

/// The step of the fake that waits at the reload arrives in the new generation, and the light it sets is shown (#354).
fn caps_lock_and_its_waiting_step_go_on_across_a_reload(backend: &str) {
    let dir = scratch("keyboard_across", backend);
    fs::write(dir.join("keyboard.json"), KEYBOARD_FAKE).expect("the fake keyboard file is written");
    let shell = Shell::start_with(&dir, KEYBOARD_BAR, backend, &["--fake", "keyboard=keyboard.json"]);
    assert_eq!(shell.texts(), vec!["caps off".to_string()], "the light starts off");

    shell.reload_after(&format!("{KEYBOARD_BAR}-- an edit\n"));
    assert_eq!(shell.status()["generation"], 2, "the reload ran");
    assert_eq!(shell.texts(), vec!["caps off".to_string()], "{backend}: the new generation keeps the light");

    shell.call("clock.advance", json!({"by": 3500}));
    shell.wait_for(|| shell.texts() == vec!["caps on".to_string()], "the step that waited at the reload arrived");
}

/// The fake clipboard of the test (ADR 0115, #292): two copies at the start, `first` (id 0) and `second` (id 1), and a copy of
/// `waited` at 2000 ms, which waits across the reload.
const CLIPBOARD_FAKE: &str = r#"{
  "entries": [{"text": "first"}, {"text": "second"}],
  "events": [{"after_ms": 2000, "copy": {"text": "waited"}}]
}"#;

/// A bar of `kachel/clipboard`: the list as `id text`, newest first, and a button that removes the entry 1.
const CLIPBOARD_BAR: &str = r#"import "kachel/shell"
import "kachel/clipboard"
import "std/array"

component Bar()
  Column {
    Box {
      id = "remove", width = 300px, height = 30px,
      on_click = fn() clipboard.remove(1) end,
      Text { id = "remove_label", text = "remove" },
    },
    Text { text = listing() },
  }
end

fn listing(): string
  array.fold(array.map(clipboard.entries(), fn(e) "{e.id} {e.text}" end), "", fn(acc, x) if acc == "" then x else "{acc} | {x}" end end)
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 60px}, Bar {})
end
"#;

/// A bar that does not use `kachel/clipboard`: a reload to it ends the history, and a reload back starts it empty.
const NO_CLIPBOARD_BAR: &str = r#"import "kachel/shell"

component Bar()
  Text { text = "no clipboard" }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 60px}, Bar {})
end
"#;

/// The history of `kachel/clipboard` goes on across a reload (ADR 0115, point 1 and point 7): the entries and the ids stay, the
/// copy that waited at the reload arrives with a new id (an id is never given twice), and a reload to a program without the
/// package ends the history, so that a reload back starts it empty.
fn a_clipboard_history_and_its_ids_go_on_across_a_reload(backend: &str) {
    let dir = scratch("clipboard_across", backend);
    fs::write(dir.join("clipboard.json"), CLIPBOARD_FAKE).expect("the fake clipboard file is written");
    let shell = Shell::start_with(&dir, CLIPBOARD_BAR, backend, &["--fake", "clipboard=clipboard.json"]);
    assert_eq!(shell.texts()[1], "1 second | 0 first", "the copies of the file, newest first");

    click_id(&shell, "bar-HEADLESS-1", "remove");
    shell.wait_for(|| shell.texts()[1] == "0 first", "the remove shows at once");

    shell.reload_after(&format!("{CLIPBOARD_BAR}-- an edit\n"));
    assert_eq!(shell.status()["generation"], 2, "the reload ran");
    assert_eq!(shell.texts()[1], "0 first", "{backend}: the new generation keeps the history");

    shell.call("clock.advance", json!({"by": 2500}));
    shell.wait_for(|| shell.texts()[1] == "2 waited | 0 first", "the copy that waited arrived with a new id");

    shell.reload_after(NO_CLIPBOARD_BAR);
    assert_eq!(shell.status()["generation"], 3, "the reload to the program without the package ran");
    shell.reload_after(&format!("{CLIPBOARD_BAR}-- back\n"));
    assert_eq!(shell.status()["generation"], 4, "the reload back ran");
    shell.wait_for(|| shell.texts()[1].is_empty(), &format!("{backend}: a reload back starts the history empty"));
}

/// A bar whose edge is the package state `edge` (it starts at `Top`). A click moves the bar to the bottom with
/// `shell.move_bar` and sets `edge`. `main` opens the bar at `anchor`, which is `edge` or a fixed edge.
fn edge_bar(anchor: &str) -> String {
    format!(
        r#"import "kachel/shell"

state edge = Top

component Bar()
  Column {{
    Text {{ text = "bar", on_click = fn()
      shell.move_bar({{output = "HEADLESS-1", from = Top, to = Bottom}})
      edge = Bottom
    end }},
    Panel {{ position = TopRight, margin = 8px, Text {{ text = "side" }} }},
  }}
end

pub fn main()
  shell.bar({{output = "HEADLESS-1", anchor = {anchor}, height = 30px}}, Bar {{}})
end
"#
    )
}

/// The names of the bar surfaces of the tree, in order.
fn bar_names(shell: &Shell) -> Vec<String> {
    let tree = shell.call("tree", json!({}));
    tree["surfaces"]
        .as_object()
        .expect("the surfaces")
        .keys()
        .filter(|name| name.starts_with("bar-"))
        .cloned()
        .collect()
}

/// The y of the TopRight panel of the bar in the tree: 38 (the bar's 30 px and the margin 8) while the bar is at the top, 8
/// once it is at the bottom, where the panel takes the top edge (ADR 0073, ADR 0120).
fn bar_y(shell: &Shell) -> f64 {
    let tree = shell.call("tree", json!({}));
    tree["surfaces"]["panel-1"]["position"]["y"].as_f64().expect("the panel has a position")
}

/// A bar moved to the bottom keeps that edge across a reload (ADR 0120): one bar, the same surface, and the package state
/// `edge` is kept as well.
fn a_moved_bar_keeps_its_edge_across_a_reload(backend: &str) {
    let dir = scratch("bar_move_reload", backend);
    let shell = Shell::start(&dir, &edge_bar("edge"), backend);
    assert_eq!(bar_names(&shell), vec!["bar-HEADLESS-1".to_string()], "{backend}: one bar at the start");
    assert_eq!(bar_y(&shell), 38.0, "{backend}: the bar starts at the top");
    let top = shell.state("main", "edge");

    shell.call("click", json!({"surface": "bar-HEADLESS-1", "x": 2, "y": 2}));
    shell.wait_for(|| bar_y(&shell) == 8.0, &format!("{backend}: the bar moves to the bottom"));
    let bottom = shell.state("main", "edge");
    assert_ne!(bottom, top, "{backend}: the click sets edge");

    shell.reload_after(&edge_bar("edge"));
    assert_eq!(bar_names(&shell), vec!["bar-HEADLESS-1".to_string()], "{backend}: still one bar, the same surface");
    assert_eq!(bar_y(&shell), 8.0, "{backend}: the bar is still at the bottom after the reload");
    assert_eq!(shell.state("main", "edge"), bottom, "{backend}: edge is kept by the reload");
}

/// A program that opens the bar at Top again after a move: the reload leaves exactly one bar, and it is at the top. The
/// bar at the bottom is closed, not kept beside it (ADR 0120, ADR 0034).
fn a_bar_the_program_opens_at_top_after_a_move_is_one_bar_at_top(backend: &str) {
    let dir = scratch("bar_move_reopen", backend);
    let shell = Shell::start(&dir, &edge_bar("edge"), backend);
    shell.call("click", json!({"surface": "bar-HEADLESS-1", "x": 2, "y": 2}));
    shell.wait_for(|| bar_y(&shell) == 8.0, &format!("{backend}: the bar moves to the bottom"));

    shell.reload_after(&edge_bar("Top"));
    assert_eq!(bar_names(&shell), vec!["bar-HEADLESS-1".to_string()], "{backend}: exactly one bar after the reload");
    assert_eq!(bar_y(&shell), 38.0, "{backend}: the bar the program opened is at the top");
}

/// A bar of a program that uses `kachel/power` (#318): its text is the number of peripherals and of blockers the package
/// gives, and `main` starts the package and watches the blockers, as a page of the control center does.
const POWER_BAR: &str = r#"import "kachel/power"
import "kachel/shell"

component Bar()
  derived held = len(power.peripherals())
  derived kept = len(power.blockers())
  Text { text = "{held} {kept}" }
end

pub fn main()
  power.start()
  power.watch_blockers(true)
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {})
end
"#;

/// The fake D-Bus of `POWER_BAR`: UPower has a phone and a headset (`EnumerateDevices`), and adds a mouse at 1200 ms. logind has
/// one inhibitor lock, and stops at 2000 ms and starts again at 2500 ms.
const POWER_DBUS: &str = r#"{
 "services": {
  "org.freedesktop.UPower": {"bus": "system", "objects": {
   "/org/freedesktop/UPower": {"org.freedesktop.UPower": {"methods": {"EnumerateDevices": {"answer": [{"Array": ["o", [{"Path": "/org/freedesktop/UPower/devices/phone_1"}, {"Path": "/org/freedesktop/UPower/devices/headset_1"}]]}]}}}},
   "/org/freedesktop/UPower/devices/phone_1": {"org.freedesktop.UPower.Device": {"properties": {"Model": {"Str": "Phone"}, "Type": {"UInt32": 8}, "PowerSupply": {"Bool": false}, "IsPresent": {"Bool": true}}}},
   "/org/freedesktop/UPower/devices/headset_1": {"org.freedesktop.UPower.Device": {"properties": {"Model": {"Str": "Headset"}, "Type": {"UInt32": 17}, "PowerSupply": {"Bool": false}, "IsPresent": {"Bool": true}}}},
   "/org/freedesktop/UPower/devices/mouse_1": {"org.freedesktop.UPower.Device": {"properties": {"Model": {"Str": "Mouse"}, "Type": {"UInt32": 5}, "PowerSupply": {"Bool": false}, "IsPresent": {"Bool": true}}}}
  }},
  "org.freedesktop.login1": {"bus": "system", "objects": {"/org/freedesktop/login1": {"org.freedesktop.login1.Manager": {"methods": {"ListInhibitors": {"answer": [{"Array": ["(ssssuu)", [{"Struct": [{"Str": "sleep"}, {"Str": "Editor"}, {"Str": "saving"}, {"Str": "block"}, {"UInt32": 1000}, {"UInt32": 42}]}]]}]}}}}}}
 },
 "events": [
  {"after_ms": 1200, "signal": {"service": "org.freedesktop.UPower", "path": "/org/freedesktop/UPower", "interface": "org.freedesktop.UPower", "name": "DeviceAdded", "args": [{"Path": "/org/freedesktop/UPower/devices/mouse_1"}]}},
  {"after_ms": 2000, "stop": "org.freedesktop.login1"},
  {"after_ms": 2500, "start": "org.freedesktop.login1"}
 ]
}
"#;

/// A reload of a program that uses `kachel/power` (#318) starts the package again (ADR 0090, point 4 keeps its state but not the
/// handlers of the old run): the devices are listed again, the watched blockers are asked again, a device added after the
/// reload is listed, and the blockers are emptied while logind is gone and asked again when it is back.
fn a_reload_keeps_the_power_package_working(backend: &str) {
    let dir = scratch("power_reload", backend);
    fs::write(dir.join("dbus.json"), POWER_DBUS).expect("the fake D-Bus is written");
    let shell = Shell::start_env(&dir, POWER_BAR, backend, &["--fake", "dbus=dbus.json"], true, &[]);
    shell.call("clock.advance", json!({"by": 50}));
    assert_eq!(shell.texts(), vec!["2 1".to_string()], "{backend}: two devices and one blocker at the start");

    shell.reload_after(&format!("-- edited\n{POWER_BAR}"));
    // The new `main` lists the devices and asks the blockers again; the answers come on the next passes of the loop.
    shell.call("clock.advance", json!({"by": 10}));
    assert_eq!(shell.texts(), vec!["2 1".to_string()], "{backend}: after the reload the devices are listed again");

    shell.call("clock.advance", json!({"by": 1100}));
    assert_eq!(shell.texts(), vec!["3 1".to_string()], "{backend}: a device added after the reload is listed");

    shell.call("clock.advance", json!({"by": 800}));
    assert_eq!(shell.texts(), vec!["3 0".to_string()], "{backend}: the blockers are empty while logind is gone");

    shell.call("clock.advance", json!({"by": 500}));
    assert_eq!(shell.texts(), vec!["3 1".to_string()], "{backend}: the watched blockers are asked when logind is back");
}

/// A bar of a program that uses `kachel/bluetooth` (#320): its text is the number of devices and the answer of the last click,
/// which counts the clicks and starts `disconnect` of the Keyboard (`dev_AA`). `main` starts the package, as a page does.
const BLUETOOTH_BAR: &str = r#"import "kachel/bluetooth"
import "kachel/shell"

fn text_of(r: Result[(), bluetooth.Problem]): string
  match r
    Ok(_) => "ok"
    Err(_) => "err"
  end
end

component Bar()
  state clicks = 0
  state answer = "none"
  derived held = len(bluetooth.devices())
  Box {
    id = "disconnect", width = 300px, height = 30px,
    on_click = fn()
      clicks = clicks + 1
      bluetooth.disconnect("/org/bluez/hci0/dev_AA", fn(r) answer = "{clicks} {text_of(r)}" end)
    end,
    Text { text = "{held} {answer}" },
  }
end

pub fn main()
  bluetooth.start()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {})
end
"#;

/// The fake BlueZ of `BLUETOOTH_BAR`: the Keyboard and the Speaker are known, the Keyboard disconnects, and the Speaker goes
/// at 1100 ms (`InterfacesRemoved`).
const BLUETOOTH_DBUS: &str = r#"{
 "services": {
  "org.bluez": {"bus": "system", "objects": {
   "/": {"org.freedesktop.DBus.ObjectManager": {"methods": {"GetManagedObjects": {"answer": [{"Dict": ["o", "a{sa{sv}}", [[{"Path": "/org/bluez/hci0"}, {"Dict": ["s", "a{sv}", [[{"Str": "org.bluez.Adapter1"}, {"Dict": ["s", "v", []]}]]]}], [{"Path": "/org/bluez/hci0/dev_AA"}, {"Dict": ["s", "a{sv}", [[{"Str": "org.bluez.Device1"}, {"Dict": ["s", "v", []]}]]]}], [{"Path": "/org/bluez/hci0/dev_BB"}, {"Dict": ["s", "a{sv}", [[{"Str": "org.bluez.Device1"}, {"Dict": ["s", "v", []]}]]]}]]]}]}}}},
   "/org/bluez/hci0": {"org.bluez.Adapter1": {"properties": {"Powered": {"Bool": true}, "PowerState": {"Str": "on"}, "Discovering": {"Bool": false}}}},
   "/org/bluez/hci0/dev_AA": {"org.bluez.Device1": {"properties": {"Address": {"Str": "00:11:22:33:44:55"}, "Alias": {"Str": "Keyboard"}, "Icon": {"Str": "input-keyboard"}, "Paired": {"Bool": true}, "Connected": {"Bool": true}}, "methods": {"Disconnect": {"answer": []}}}},
   "/org/bluez/hci0/dev_BB": {"org.bluez.Device1": {"properties": {"Address": {"Str": "00:11:22:33:44:56"}, "Alias": {"Str": "Speaker"}, "Icon": {"Str": "audio-card"}, "Paired": {"Bool": true}, "Connected": {"Bool": false}}}}
  }}
 },
 "events": [
  {"after_ms": 1100, "signal": {"service": "org.bluez", "path": "/", "interface": "org.freedesktop.DBus.ObjectManager", "name": "InterfacesRemoved", "args": [{"Path": "/org/bluez/hci0/dev_BB"}, {"Array": ["s", [{"Str": "org.bluez.Device1"}]]}]}}
 ]
}
"#;

/// A reload of a program that uses `kachel/bluetooth` (#320) starts the package again (ADR 0090, point 4 keeps its state but
/// not the handlers): the devices are listed again, a device that goes after the reload is taken off the list, and a click
/// after the reload starts an action whose answer comes to the bar (the count of the clicks goes on from the one before).
fn a_reload_keeps_the_bluetooth_package_working(backend: &str) {
    let dir = scratch("bluetooth_reload", backend);
    fs::write(dir.join("dbus.json"), BLUETOOTH_DBUS).expect("the fake D-Bus is written");
    let shell = Shell::start_env(&dir, BLUETOOTH_BAR, backend, &["--fake", "dbus=dbus.json"], true, &[]);
    shell.call("clock.advance", json!({"by": 50}));
    assert_eq!(shell.texts(), vec!["2 none".to_string()], "{backend}: two devices at the start");

    shell.call("click", json!({"surface": "bar-HEADLESS-1", "x": 2, "y": 2}));
    shell.call("clock.advance", json!({"by": 10}));
    assert_eq!(shell.texts(), vec!["2 1 ok".to_string()], "{backend}: the action answers before the reload");

    shell.reload_after(&format!("-- edited\n{BLUETOOTH_BAR}"));
    // The new `main` lists the devices again: the list is still the two devices.
    shell.call("clock.advance", json!({"by": 10}));
    assert_eq!(shell.texts(), vec!["2 1 ok".to_string()], "{backend}: after the reload the devices are listed again");

    shell.call("clock.advance", json!({"by": 1100}));
    assert_eq!(
        shell.texts(),
        vec!["1 1 ok".to_string()],
        "{backend}: a device that goes after the reload is taken off the list"
    );

    shell.call("click", json!({"surface": "bar-HEADLESS-1", "x": 2, "y": 2}));
    shell.call("clock.advance", json!({"by": 10}));
    assert_eq!(
        shell.texts(),
        vec!["1 2 ok".to_string()],
        "{backend}: a click after the reload starts an action and answers"
    );
}

/// A bar of a program that uses `kachel/network` (#323): a click joins `Shop` on the first Wi-Fi adapter and writes the answer
/// (its clicks, and `ok` or `err`); `main` starts the package, as a page does.
const NETWORK_BAR: &str = r#"import "kachel/network"
import "kachel/shell"

fn text_of(r: Result[(), network.Problem]): string
  match r
    Ok(_) => "ok"
    Err(_) => "err"
  end
end

component Bar()
  state clicks = 0
  state answer = "none"
  Box {
    id = "join", width = 300px, height = 30px,
    on_click = fn()
      clicks = clicks + 1
      network.join("Shop", "password1", fn(r) answer = "{clicks} {text_of(r)}" end)
    end,
    Text { text = answer },
  }
end

pub fn main()
  network.start()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {})
end
"#;

/// The fake NetworkManager of `NETWORK_BAR`: one Wi-Fi adapter with `Shop` (WPA-PSK) around. A join is answered after 50 ms
/// with the connection `Settings/5`; the adapter is connecting at 150 ms (state 40) and connected at 400 ms (state 100).
const NETWORK_DBUS: &str = r#"{
 "services": {
  "org.freedesktop.NetworkManager": {"bus": "system", "objects": {
   "/org/freedesktop/NetworkManager": {"org.freedesktop.NetworkManager": {"properties": {"WirelessEnabled": {"Bool": true}, "WirelessHardwareEnabled": {"Bool": true}, "Devices": {"Array": ["o", [{"Path": "/org/freedesktop/NetworkManager/Devices/1"}]]}, "ActiveConnections": {"Array": ["o", []]}, "PrimaryConnectionType": {"Str": ""}}, "methods": {"AddAndActivateConnection": {"answer": [{"Path": "/org/freedesktop/NetworkManager/Settings/5"}, {"Path": "/org/freedesktop/NetworkManager/ActiveConnection/5"}], "after_ms": 50}}}},
   "/org/freedesktop/NetworkManager/Devices/1": {"org.freedesktop.NetworkManager.Device": {"properties": {"DeviceType": {"UInt32": 2}, "State": {"UInt32": 30}, "ActiveConnection": {"Path": "/"}}, "methods": {"Disconnect": {"answer": []}}}, "org.freedesktop.NetworkManager.Device.Wireless": {"properties": {"AccessPoints": {"Array": ["o", [{"Path": "/org/freedesktop/NetworkManager/AccessPoints/1"}]]}, "ActiveAccessPoint": {"Path": "/"}}}},
   "/org/freedesktop/NetworkManager/AccessPoints/1": {"org.freedesktop.NetworkManager.AccessPoint": {"properties": {"Ssid": {"Bytes": "U2hvcA=="}, "Strength": {"Byte": 60}, "Flags": {"UInt32": 1}, "WpaFlags": {"UInt32": 0}, "RsnFlags": {"UInt32": 256}}}},
   "/org/freedesktop/NetworkManager/Settings": {"org.freedesktop.NetworkManager.Settings": {"properties": {"Connections": {"Array": ["o", []]}}}},
   "/org/freedesktop/NetworkManager/Settings/5": {"org.freedesktop.NetworkManager.Settings.Connection": {"methods": {"Delete": {"answer": []}}}}
  }}
 },
 "events": [
  {"after_ms": 150, "set": {"service": "org.freedesktop.NetworkManager", "path": "/org/freedesktop/NetworkManager/Devices/1", "interface": "org.freedesktop.NetworkManager.Device", "name": "State", "value": {"UInt32": 40}}},
  {"after_ms": 150, "signal": {"service": "org.freedesktop.NetworkManager", "path": "/org/freedesktop/NetworkManager/Devices/1", "interface": "org.freedesktop.NetworkManager.Device", "name": "StateChanged", "args": [{"UInt32": 40}, {"UInt32": 30}, {"UInt32": 0}]}},
  {"after_ms": 400, "set": {"service": "org.freedesktop.NetworkManager", "path": "/org/freedesktop/NetworkManager/Devices/1", "interface": "org.freedesktop.NetworkManager.Device", "name": "State", "value": {"UInt32": 100}}},
  {"after_ms": 400, "signal": {"service": "org.freedesktop.NetworkManager", "path": "/org/freedesktop/NetworkManager/Devices/1", "interface": "org.freedesktop.NetworkManager.Device", "name": "StateChanged", "args": [{"UInt32": 100}, {"UInt32": 40}, {"UInt32": 0}]}}
 ]
}
"#;

/// The lines of the fake log of `kachel/network` that delete a connection (`Delete` sent to NetworkManager).
fn network_deletes(dir: &Path) -> Vec<String> {
    fs::read_to_string(dir.join("network.log"))
        .unwrap_or_default()
        .lines()
        .filter(|line| line.contains("\"method\":\"Delete\""))
        .map(str::to_string)
        .collect()
}

/// A reload of a program that uses `kachel/network` (#323) starts the package again (ADR 0090, point 4 keeps its state but not
/// the handlers). A join that is open at the reload (answered, its adapter connecting) is undone by the new `start`: NetworkManager
/// receives `Delete` of its connection. A join that is connected at the reload is kept, and nothing is deleted.
fn a_reload_keeps_the_network_package_working(backend: &str) {
    let dir = scratch("network_reload", backend);
    fs::write(dir.join("dbus.json"), NETWORK_DBUS).expect("the fake D-Bus is written");
    let shell =
        Shell::start_with(&dir, NETWORK_BAR, backend, &["--fake", "dbus=dbus.json", "--fake-log", "network.log"]);
    shell.call("clock.advance", json!({"by": 50}));
    click_id(&shell, "bar-HEADLESS-1", "join");
    shell.call("clock.advance", json!({"by": 60}));
    assert_eq!(shell.texts(), vec!["1 ok".to_string()], "{backend}: the join is answered");

    shell.call("clock.advance", json!({"by": 90}));
    shell.reload_after(&format!("-- edited\n{NETWORK_BAR}"));
    shell.call("clock.advance", json!({"by": 10}));
    let deletes = network_deletes(&dir);
    assert_eq!(deletes.len(), 1, "{backend}: the open join is undone once: {deletes:?}");
    assert!(
        deletes[0].contains("/org/freedesktop/NetworkManager/Settings/5"),
        "{backend}: the connection of the join: {deletes:?}"
    );

    click_id(&shell, "bar-HEADLESS-1", "join");
    shell.call("clock.advance", json!({"by": 60}));
    assert_eq!(shell.texts(), vec!["2 ok".to_string()], "{backend}: a join after the reload is answered");
    shell.call("clock.advance", json!({"by": 180}));

    shell.reload_after(&format!("-- edited again\n{NETWORK_BAR}"));
    shell.call("clock.advance", json!({"by": 10}));
    assert_eq!(
        network_deletes(&dir).len(),
        1,
        "{backend}: the connected join is kept: nothing is deleted at the second reload"
    );
}

/// A bar whose join writes the answer into a program `state`, which a reload keeps (ADR 0053): a callback of the old program
/// that runs after the reload would show in the bar.
const NETWORK_LATE_BAR: &str = r#"import "kachel/network"
import "kachel/shell"

state last = "none"

fn text_of(r: Result[(), network.Problem]): string
  match r
    Ok(_) => "ok"
    Err(_) => "err"
  end
end

component Bar()
  Box {
    id = "join", width = 300px, height = 30px,
    on_click = fn()
      network.join("Shop", "password1", fn(r) last = text_of(r) end)
    end,
    Text { text = last },
  }
end

pub fn main()
  network.start()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {})
end
"#;

/// A reload while a join is open (#323, F5): the new `start` drops the open calls without running their callbacks, so the
/// old callback writes nothing into the bar. The fake NetworkManager of `NETWORK_BAR` answers after 300 ms here: a reload
/// advances the clock by 100 ms, so an answer of 50 ms would come during the reload.
fn a_reload_drops_the_callback_of_an_open_join(backend: &str) {
    let dir = scratch("network_reload_open", backend);
    let slow = NETWORK_DBUS.replace("\"after_ms\": 50}", "\"after_ms\": 300}");
    assert_ne!(slow, NETWORK_DBUS, "the answer of AddAndActivateConnection is slowed");
    fs::write(dir.join("dbus.json"), slow).expect("the fake D-Bus is written");
    let shell =
        Shell::start_with(&dir, NETWORK_LATE_BAR, backend, &["--fake", "dbus=dbus.json", "--fake-log", "network.log"]);
    shell.call("clock.advance", json!({"by": 50}));
    click_id(&shell, "bar-HEADLESS-1", "join");
    shell.call("clock.advance", json!({"by": 10}));
    shell.reload_after(&format!("-- edited\n{NETWORK_LATE_BAR}"));
    shell.call("clock.advance", json!({"by": 300}));
    assert_eq!(shell.texts(), vec!["none".to_string()], "{backend}: the old callback writes nothing");
}

on_both_backends!(
    a_settings_file_is_followed_across_a_reload,
    a_reload_drops_the_callback_of_an_open_join,
    a_reload_keeps_the_network_package_working,
    a_reload_keeps_the_bluetooth_package_working,
    a_moved_bar_keeps_its_edge_across_a_reload,
    a_bar_the_program_opens_at_top_after_a_move_is_one_bar_at_top,
    an_edit_of_a_text_shows_in_the_next_tree,
    a_reload_keeps_the_power_package_working,
    apps_follow_the_directories_and_keep_the_list_over_a_reload,
    a_change_after_a_reload_runs_the_new_handler_once,
    a_click_that_writes_a_state_runs_the_change_handler_once,
    reload_runs_at_once_without_the_debounce,
    reload_with_an_error_keeps_the_version,
    reload_needs_a_reloading_shell,
    reload_then_tree_answers_across_the_gap,
    a_parked_wait_answers_in_the_generation_after_a_reload,
    requests_behind_a_reload_are_answered_by_the_new_generation,
    a_call_behind_a_reload_is_answered_by_the_new_generation,
    a_call_whose_caller_has_closed_is_not_run_after_a_reload,
    the_socket_file_is_removed_when_the_run_ends_after_a_reload,
    a_reload_to_no_surface_keeps_the_socket,
    no_reload_keeps_the_running_version,
    a_bar_is_reused_across_a_reload,
    a_scroll_keeps_its_offset_across_a_reload_and_is_limited_by_shorter_content,
    a_text_field_keeps_its_cursor_across_a_reload,
    an_autofocus_field_takes_the_first_key_and_keeps_its_cursor_across_a_reload,
    a_clipboard_is_kept_across_a_reload,
    an_idle_watch_is_kept_across_a_reload,
    a_night_light_is_given_back_when_the_program_no_longer_uses_it,
    a_window_keeps_its_surface_its_size_and_its_state_across_a_reload,
    a_state_survives_an_edit_elsewhere,
    a_component_below_a_component_body_if_keeps_its_state_across_an_edit,
    a_state_is_reset_when_its_type_changes,
    a_generic_decode_follows_the_type_of_its_call_after_an_edit,
    a_vector_state_survives_an_edit_elsewhere,
    a_vector_state_is_reset_when_its_type_changes,
    a_regex_in_state_survives_a_reload,
    records_and_arrays_in_state_survive_a_reload,
    an_enum_in_state_is_reset_when_its_variants_change,
    a_closure_in_state_is_carried_on_the_jit_only,
    a_closure_in_state_runs_after_an_edit_elsewhere,
    an_edit_with_a_type_error_keeps_the_old_tree_and_reports_the_diagnostic,
    virtual_time_goes_on_across_a_reload,
    a_reload_of_one_file_of_the_example_bar_is_fast,
    scripted_niri_events_and_the_fake_log_go_on_across_a_reload,
    scripted_audio_events_go_on_across_a_reload,
    a_volume_set_by_a_click_and_the_audio_log_go_on_across_a_reload,
    a_port_chosen_by_a_click_goes_on_across_a_reload,
    the_sets_of_a_bar_go_on_across_a_reload,
    scripted_brightness_and_a_set_go_on_across_a_reload,
    caps_lock_and_its_waiting_step_go_on_across_a_reload,
    a_clipboard_history_and_its_ids_go_on_across_a_reload,
    a_write_before_a_reload_is_read_after_it,
    a_save_between_the_compile_and_the_watch_is_reloaded,
    a_reload_compiles_only_what_the_edit_changes,
    a_shader_added_by_an_edit_is_shown_after_the_reload,
    a_shader_file_edit_shows_the_new_look_and_keeps_the_state,
    a_faulty_shader_file_keeps_the_old_look_and_reports_the_diagnostic,
    a_deleted_shader_file_keeps_the_old_look_and_reports_the_diagnostic,
    a_changed_params_of_a_shader_file_is_reported_in_the_program,
    a_kachel_shader_function_edit_shows_the_new_look_and_keeps_the_state,
    an_edited_helper_of_another_package_shows_the_new_look_and_keeps_the_state,
    a_faulty_kachel_shader_keeps_the_old_look_and_reports_the_code,
    a_renumbered_kachel_shader_is_not_taken_for_the_old_one,
    a_fixed_picture_edit_reloads_and_keeps_the_state,
    a_font_file_change_reloads_when_the_program_uses_font,
    a_font_file_change_is_no_reload_without_font,
    a_call_open_at_a_reload_is_never_answered_by_the_old_generation,
    a_picture_of_pixels_is_ready_in_the_first_frame_after_a_reload,
    a_broken_fixed_picture_keeps_the_old_look_and_the_good_one_is_taken,
    a_changed_computed_picture_is_read_again_without_a_reload,
    a_changed_computed_picture_outside_the_project_is_read_again,
    a_changed_computed_picture_in_a_hidden_directory_is_read_again,
    a_computed_picture_that_is_missing_is_read_when_the_file_appears,
    a_broken_computed_picture_fails_once_per_change_and_the_good_one_is_taken,
    a_computed_png_replaced_by_a_jpeg_under_the_same_name_shows_the_jpeg,
    a_computed_picture_is_kept_over_a_source_reload,
    no_reload_turns_the_pictures_off,
    a_package_state_survives_an_edit_elsewhere,
    a_package_state_is_reset_when_its_type_changes_and_back,
    a_package_state_is_reset_when_it_is_renamed,
    a_root_package_state_survives_an_edit_and_its_readers_show_it,
    fs_sources_follow_real_files,
    the_picker_follows_its_directory,
    the_picker_without_a_background_changes_the_colors,
    the_remembered_choice_survives_a_restart,
    the_remembered_files_that_cannot_be_used_are_named,
    a_running_shell_prints_its_lines_at_once,
    a_renamed_field_of_an_imported_type_is_refused_like_check_and_then_reloads,
);

/// A bar whose `load` box asks the fake D-Bus for `Rgb` pixels (ADR 0106): the answer is kept in the state `data`, and the
/// picture of it is shown by `icons.pixels`. `label` is the text of the bar, so that an edit changes the program.
fn pixel_bar(label: &str) -> String {
    const PROGRAM: &str = r#"import "kachel/shell"
import "kachel/dbus"
import "kachel/icons"

fn target(): dbus.Target
  {bus = dbus.Session, service = "org.example.Pixels", path = "/org/example/Pixels", interface = "org.example.Pixels"}
end

fn answer(r: Result[[dbus.Value], dbus.Error]): Option[Bytes]
  match r
    Ok(values) => dbus.as_bytes(values[0])
    Err(_) => None
  end
end

fn picture(data: Option[Bytes]): Paint
  match data
    Some(d) => Image(icons.pixels(d, 2, 2, 8, icons.Rgb, 16))
    None => Fill(#00000000)
  end
end

fn keep(r: Result[[dbus.Value], dbus.Error]): [{name: string, data: Bytes}]
  match answer(r)
    Some(d) => [{name = "rgb", data = d}]
    None => []
  end
end

component Bar()
  state data: Option[Bytes] = None
  state kept: [{name: string, data: Bytes}] = []
  Column { align = Stretch,
    Box {
      id = "load", width = 40px, height = 40px, paint = [Fill(#334155ff)],
      on_click = fn() dbus.call(target(), "Rgb", [], fn(r)
        data = answer(r)
        kept = keep(r)
      end) end,
    },
    Box { id = "picture", width = 40px, height = 40px, paint = [picture(data)] },
    Text { text = "LABEL" },
  }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 120px}, Bar {})
end
"#;
    PROGRAM.replace("LABEL", label)
}

/// Pixels of a picture (ADR 0106) are ready in the first tree after a reload, and their state is kept: the same key, the
/// picture at once, the bytes in the state and in a record of an array (`bytes(N)`). A value that is not changed by an
/// edit is not read again.
fn a_picture_of_pixels_is_ready_in_the_first_frame_after_a_reload(backend: &str) {
    let dir = scratch("pixels_reload", backend);
    let fake = r#"{"services": {"org.example.Pixels": {"objects": {"/org/example/Pixels": {"org.example.Pixels": {"methods": {
        "Rgb": {"answer": [{"Bytes": "AQIDBAUG7u4HCAkKCww="}]}}}}}}}}"#;
    fs::write(dir.join("dbus.json"), fake).expect("the fake is written");
    let shell = Shell::start_with(&dir, &pixel_bar("first"), backend, &["--fake", "dbus=dbus.json"]);
    let click = || {
        for action in ["move", "down", "up"] {
            let args = ["pointer", "surface=bar-HEADLESS-1", "x=20", "y=20", &format!("action={action}")];
            let output = inspect_cli(&shell.socket, &args);
            assert!(output.status.success(), "{backend}: the pointer: {}", stderr_of(&output));
        }
    };
    click();
    shell.call("clock.advance", json!({"by": 50}));
    shell.wait_for(|| shell.picture().is_some_and(|(state, _)| state == "ready"), "the picture of pixels is ready");
    let before = shell.images();
    assert_eq!(before.len(), 1, "{backend}: one picture");
    assert!(before[0].get("file").is_none(), "{backend}: a picture of pixels has no file: {}", before[0]);
    let key = before[0]["pixels"].clone();
    assert!(key.as_str().is_some_and(|key| key.len() == 16), "{backend}: a key of 16 hex digits: {key}");

    shell.reload_after(&pixel_bar("second"));

    assert_eq!(shell.texts(), vec!["second".to_string()], "{backend}: the edit is shown");
    let after = shell.images();
    assert_eq!(after.len(), 1, "{backend}: the picture is still shown");
    assert_eq!(after[0]["state"], json!("ready"), "{backend}: ready in the first tree after the reload");
    assert_eq!(after[0]["pixels"], key, "{backend}: the same content key");
    assert!(shell.state("Bar", "data").to_string().contains("bytes(14)"), "{backend}: the state holds the bytes");
    let kept = shell.state("Bar", "kept").to_string();
    assert!(kept.contains("bytes(14)"), "{backend}: a record in an array holds the bytes after the reload: {kept}");
}

/// The program of the `std/fs` sources on the real files of the home directory (ADR 0093): the text of `~/note` and the
/// entries of `~/inbox`, each in one text of the bar.
const FS_SOURCES: &str = r#"import "kachel/shell"
import "std/fs"

fn text_of(result: Result[string, string]): string
  match result
    Ok(text) => text
    Err(e) => "err: {e}"
  end
end

component Bar()
  Column {
    Text { id = "note", text = text_of(fs.watch("~/note")) },
    Text { id = "listing", text = show(fs.list("~/inbox")) },
  }
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {})
end
"#;

/// Whether one of the texts of the shell is `text` or contains it.
fn has_text(shell: &Shell, text: &str) -> bool {
    shell.texts().iter().any(|shown| shown == text || shown.contains(text))
}

/// Waits until `condition` holds, for at most 2 s. The sources of `std/fs` are seen within that time (ADR 0093).
fn within_2_seconds(what: &str, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while !condition() {
        assert!(Instant::now() < deadline, "{what} within 2 s");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The CPU time of a process in clock ticks (utime and stime of `/proc/PID/stat`, fields 14 and 15).
fn cpu_ticks(pid: u32) -> u64 {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).expect("the stat of the shell");
    // The name of the program is in parentheses and may hold spaces: the fields count from after the last `)`.
    let after = stat.rsplit_once(')').expect("the stat has a name").1;
    let fields: Vec<&str> = after.split_whitespace().collect();
    fields[11].parse::<u64>().expect("utime") + fields[12].parse::<u64>().expect("stime")
}

/// The sources of `std/fs` follow the real files: a file that is replaced, deleted and made again, and a listed directory
/// that gets a file, each shown in the tree within 2 s. Then the idle shell uses at most 2 clock ticks in 1 s. The run has
/// its own `HOME` and `XDG_*` directories, so the real home is not touched.
fn fs_sources_follow_real_files(backend: &str) {
    let dir = scratch("fs", backend);
    let home = dir.join("home");
    fs::create_dir_all(home.join("inbox")).expect("the home directory");
    fs::write(home.join("note"), "one").expect("the file is written");
    fs::write(home.join("inbox/a.png"), "png").expect("the entry is written");
    let xdg = dir.join("xdg");
    let env = [
        ("HOME", home.to_str().expect("a UTF-8 path")),
        ("XDG_STATE_HOME", xdg.to_str().expect("a UTF-8 path")),
        ("XDG_CONFIG_HOME", xdg.to_str().expect("a UTF-8 path")),
        ("XDG_CACHE_HOME", xdg.to_str().expect("a UTF-8 path")),
    ];
    let shell = Shell::start_env(&dir, FS_SOURCES, backend, &[], false, &env);

    within_2_seconds("the text of the file is shown", || has_text(&shell, "one"));
    within_2_seconds("the listing has the file", || has_text(&shell, "a.png"));

    // A replace by `rename`, as an editor does it.
    fs::write(home.join("note.new"), "two").expect("the new file is written");
    fs::rename(home.join("note.new"), home.join("note")).expect("the file is replaced");
    within_2_seconds("the replaced file is shown", || has_text(&shell, "two"));

    // Deleted: the error, with the path as the program wrote it.
    fs::remove_file(home.join("note")).expect("the file is deleted");
    within_2_seconds("the deleted file is an error", || has_text(&shell, "err: cannot read ~/note"));

    // Made again: the text is back.
    fs::write(home.join("note"), "three").expect("the file is made again");
    within_2_seconds("the file made again is shown", || has_text(&shell, "three"));

    // A file added to the listed directory is in the listing.
    fs::write(home.join("inbox/new.txt"), "x").expect("the entry is added");
    within_2_seconds("the listing has the added file", || has_text(&shell, "new.txt"));

    // Idle: the sources wait on inotify, so the shell does not spin.
    let pid = shell.child.id();
    let before = cpu_ticks(pid);
    std::thread::sleep(Duration::from_secs(1));
    let used = cpu_ticks(pid) - before;
    assert!(used <= 2, "{backend}: the idle shell used {used} clock ticks in 1 s");
}

/// The picker of the example bar and its wallpaper package (M10-14, ADR 0091): the scratch copy has them beside the
/// other files of the bar (the root package takes every file of its directory, the package `wallpaper` its own
/// directory).
const EXAMPLE_PICKER: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/bar/picker.kl"));
const EXAMPLE_WALLPAPER: &str =
    include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/bar/wallpaper/wallpaper.kl"));

/// The picker and the wallpaper package of the example bar in the scratch directory `dir`, with `wallpaper_kl` as the
/// file of the package. The example `main.kl` needs them.
fn write_wallpaper_package(dir: &Path, wallpaper_kl: &str) {
    fs::write(dir.join("picker.kl"), EXAMPLE_PICKER).expect("picker.kl is written");
    fs::create_dir_all(dir.join("wallpaper")).expect("the wallpaper directory is made");
    fs::write(dir.join("wallpaper").join("wallpaper.kl"), wallpaper_kl).expect("wallpaper.kl is written");
}

/// The example bar in the scratch directory `dir`, with `wallpaper_kl` as the file of the wallpaper package.
fn write_picker_bar(dir: &Path, wallpaper_kl: &str) {
    fs::write(dir.join("bar.kl"), EXAMPLE_BAR).expect("bar.kl is written");
    fs::write(dir.join("calendar.kl"), EXAMPLE_CALENDAR).expect("calendar.kl is written");
    fs::write(dir.join("pill.png"), EXAMPLE_PILL).expect("pill.png is written");
    write_example_packages(dir);
    write_wallpaper_package(dir, wallpaper_kl);
    // The photo demo of the bar and the clock's font (`Kachel Mono`) are files of the project too.
    fs::write(dir.join("photo.jpg"), BASELINE_JPEG).expect("photo.jpg is written");
    fs::create_dir_all(dir.join("fonts")).expect("the fonts directory is made");
    let example_fonts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/bar/fonts");
    for file in ["KachelMono-Regular.ttf", "KachelMono-Bold.ttf", "LICENSE-DejaVu.txt"] {
        fs::copy(example_fonts.join(file), dir.join("fonts").join(file)).expect("a font of the bar is copied");
    }
}

/// The environment of a run whose `HOME` is `home`: the real home and its `XDG_*` directories are not touched.
fn home_env(home: &Path, xdg: &Path) -> [(&'static str, String); 4] {
    let text = |path: &Path| path.to_str().expect("a UTF-8 path").to_string();
    [("HOME", text(home)), ("XDG_STATE_HOME", text(xdg)), ("XDG_CONFIG_HOME", text(xdg)), ("XDG_CACHE_HOME", text(xdg))]
}

/// Clicks the wallpaper button (`#wallpaper`) of the example bar on HEADLESS-1: the picker window opens.
fn open_picker(shell: &Shell) {
    let out = inspect_cli(&shell.socket, &["click", "surface=bar-HEADLESS-1", "node=#wallpaper"]);
    assert!(out.status.success(), "the picker opens: {}", stderr_of(&out));
}

/// The ids of the nodes of the tree, the nodes of every surface included.
fn collect_ids(node: &Json, out: &mut Vec<String>) {
    if let Some(id) = node["id"].as_str() {
        out.push(id.to_string());
    }
    for child in node["children"].as_array().into_iter().flatten() {
        collect_ids(child, out);
    }
}

/// Whether a node with `id` is in the tree of some surface.
fn has_node(shell: &Shell, id: &str) -> bool {
    let tree = shell.call("tree", json!({}));
    let mut ids = Vec::new();
    for scene in tree["surfaces"].as_object().into_iter().flat_map(|s| s.values()) {
        collect_ids(&scene["root"], &mut ids);
    }
    ids.iter().any(|shown| shown == id)
}

/// The name of the surface of the picker window: the one whose tree has the search field (#256).
fn picker_surface(shell: &Shell) -> String {
    let tree = shell.call("tree", json!({}));
    for (name, scene) in tree["surfaces"].as_object().into_iter().flatten() {
        let mut ids = Vec::new();
        collect_ids(&scene["root"], &mut ids);
        if ids.iter().any(|id| id == "picker-search") {
            return name.clone();
        }
    }
    panic!("the picker window is not in the tree");
}

/// The names of the surfaces in the tree.
fn surface_names(shell: &Shell) -> Vec<String> {
    let tree = shell.call("tree", json!({}));
    tree["surfaces"].as_object().into_iter().flat_map(|s| s.keys().cloned()).collect()
}

/// The wallpaper picker follows its directory (M10-14, ADR 0091): with no directory the window says so, an empty one
/// gets the other hint, a picture added to it is a thumbnail, and a removed picture is gone again. The run's `HOME` is
/// the scratch directory.
fn the_picker_follows_its_directory(backend: &str) {
    let dir = scratch("picker", backend);
    write_picker_bar(&dir, EXAMPLE_WALLPAPER);
    let home = dir.join("home");
    fs::create_dir_all(&home).expect("the home directory");
    let env = home_env(&home, &dir.join("xdg"));
    let env: Vec<(&str, &str)> = env.iter().map(|(name, value)| (*name, value.as_str())).collect();
    let shell = Shell::start_env(&dir, EXAMPLE_MAIN, backend, &[], false, &env);

    open_picker(&shell);
    within_2_seconds("the picker says there is no directory", || has_text(&shell, "there is no such directory yet"));
    let pictures = home.join("Pictures").join("Wallpapers");
    fs::create_dir_all(&pictures).expect("the directory of the pictures");
    within_2_seconds("the picker says the directory has no pictures", || {
        has_text(&shell, "it has no JPEG, PNG or WebP yet")
    });
    fs::write(pictures.join("a.png"), OK_PICTURE).expect("the picture is written");
    within_2_seconds("a picture of the directory is a thumbnail", || has_node(&shell, "thumbnail-a.png"));
    fs::remove_file(pictures.join("a.png")).expect("the picture is removed");
    within_2_seconds("the removed picture is gone", || !has_node(&shell, "thumbnail-a.png"));
}

/// Without a background (`wallpaper.enabled` is false, for users of another wallpaper program) no `background-*`
/// surface is made, and a choice changes the colors only (M10-14, ADR 0091).
fn the_picker_without_a_background_changes_the_colors(backend: &str) {
    let dir = scratch("picker-off", backend);
    let disabled = EXAMPLE_WALLPAPER.replace("pub let enabled: bool = true", "pub let enabled: bool = false");
    assert_ne!(disabled, EXAMPLE_WALLPAPER, "the example wallpaper is enabled");
    write_picker_bar(&dir, &disabled);
    let home = dir.join("home");
    let pictures = home.join("Pictures").join("Wallpapers");
    fs::create_dir_all(&pictures).expect("the directory of the pictures");
    fs::write(pictures.join("a.png"), OK_PICTURE).expect("the picture is written");
    let env = home_env(&home, &dir.join("xdg"));
    let env: Vec<(&str, &str)> = env.iter().map(|(name, value)| (*name, value.as_str())).collect();
    let shell = Shell::start_env(&dir, EXAMPLE_MAIN, backend, &[], false, &env);

    open_picker(&shell);
    within_2_seconds("the thumbnail is shown", || has_node(&shell, "thumbnail-a.png"));
    let backgrounds: Vec<String> =
        surface_names(&shell).into_iter().filter(|name| name.starts_with("background-")).collect();
    assert!(backgrounds.is_empty(), "{backend}: no background is made: {backgrounds:?}");

    let surface = picker_surface(&shell);
    let out = inspect_cli(&shell.socket, &["click", &format!("surface={surface}"), "node=#thumbnail-a.png"]);
    assert!(out.status.success(), "{backend}: the picture is chosen: {}", stderr_of(&out));
    within_2_seconds("the colors are those of the picture", || shell.state("theme", "source") == json!("Material"));
    let layers = shell.state("wallpaper", "layers");
    assert_eq!(layers.as_array().map(Vec::len), Some(1), "{backend}: the choice is held: {layers}");
}

/// Clicks the node at `path` of `surface` on the shell, and asserts that the click is answered.
fn click_path(shell: &Shell, surface: &str, path: &str) {
    let out = inspect_cli(&shell.socket, &["click", &format!("surface={surface}"), &format!("node={path}")]);
    assert!(out.status.success(), "the click on {surface} {path}: {}", stderr_of(&out));
}

/// Clicks the node with `id` on the surface `surface` of the shell, and asserts that the click is answered.
fn click_id(shell: &Shell, surface: &str, id: &str) {
    let out = inspect_cli(&shell.socket, &["click", &format!("surface={surface}"), &format!("node=#{id}")]);
    assert!(out.status.success(), "the click on {surface} #{id}: {}", stderr_of(&out));
}

/// The remembered choice of the example bar (M10-15): a picture and the light theme that were chosen are written to the
/// state directory, and a shell that starts again shows the same colors and the same picture from its first frame. The
/// run's `HOME` and state directory are in the scratch directory, so the real state is not touched.
fn the_remembered_choice_survives_a_restart(backend: &str) {
    let dir = scratch("remember", backend);
    write_picker_bar(&dir, EXAMPLE_WALLPAPER);
    let home = dir.join("home");
    let pictures = home.join("Pictures").join("Wallpapers");
    fs::create_dir_all(&pictures).expect("the directory of the pictures");
    fs::write(pictures.join("a.png"), OK_PICTURE).expect("the picture is written");
    let xdg = dir.join("xdg");
    let env = home_env(&home, &xdg);
    let env: Vec<(&str, &str)> = env.iter().map(|(name, value)| (*name, value.as_str())).collect();
    let state = xdg.join("kachel-bar");

    let shell = Shell::start_env(&dir, EXAMPLE_MAIN, backend, &[], true, &env);
    open_picker(&shell);
    within_2_seconds("the thumbnail is shown", || has_node(&shell, "thumbnail-a.png"));
    let surface = picker_surface(&shell);
    click_id(&shell, &surface, "thumbnail-a.png");
    within_2_seconds("the picture is shown", || shell.state("wallpaper", "shown") == json!(1));

    // The picker is a window of its own (#256): a click on the bar reaches the bar and switches to light. The loop
    // only repeats the click if the first one did not switch.
    for _ in 0..2 {
        if shell.state("theme", "dark") == json!(false) {
            break;
        }
        click_path(&shell, "bar-HEADLESS-1", "0/0/1/2/0");
        shell.call("clock.advance", json!({"by": 400}));
    }
    assert_eq!(shell.state("theme", "dark"), json!(false), "{backend}: the light theme is chosen");

    let theme: Json =
        serde_json::from_str(&fs::read_to_string(state.join("theme.json")).expect("theme.json is written"))
            .expect("theme.json is JSON");
    assert_eq!(theme["dark"], json!(false), "{backend}: the memory has the light theme");
    assert_eq!(theme["source"], json!("Material"), "{backend}: the memory has the Material scheme of the picture");
    let wallpaper: Json =
        serde_json::from_str(&fs::read_to_string(state.join("wallpaper.json")).expect("wallpaper.json is written"))
            .expect("wallpaper.json is JSON");
    assert_eq!(wallpaper["path"], json!("~/Pictures/Wallpapers/a.png"), "{backend}: the memory has the picture");
    let colors = shell.call("state.get", json!({"path": "theme"}))["derived"]["colors"].clone();
    let layers = shell.call("state.get", json!({"path": "wallpaper"}))["state"]["layers"].clone();
    drop(shell);

    // A new run reads the memory before its first frame: the same state, with no fade to wait for.
    let shell = Shell::start_env(&dir, EXAMPLE_MAIN, backend, &[], true, &env);
    assert_eq!(shell.state("theme", "dark"), json!(false), "{backend}: the light theme is remembered");
    assert_eq!(shell.state("theme", "source"), json!("Material"), "{backend}: the Material scheme is remembered");
    assert_eq!(shell.call("state.get", json!({"path": "theme"}))["derived"]["colors"], colors, "{backend}: the colors");
    assert_eq!(
        shell.call("state.get", json!({"path": "wallpaper"}))["state"]["layers"],
        layers,
        "{backend}: the layers"
    );
    assert_eq!(shell.state("wallpaper", "shown"), json!(1), "{backend}: the picture is shown from the start");
}

/// A shell started in `dir` with its stdout on a pipe: the lines of the stdout come on the returned channel as they are
/// written. The shell is stopped when the guard goes out of scope.
fn shell_with_stdout(
    dir: &Path,
    backend: &str,
    env: &[(&str, &str)],
) -> (KillOnDrop, std::sync::mpsc::Receiver<String>) {
    let mut command = common::kachel();
    command
        .envs(env.iter().copied())
        .current_dir(dir)
        .args(["run", "--headless"])
        .with_backend(backend)
        .arg(".")
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command.spawn().expect("the shell starts");
    let stdout = child.stdout.take().expect("the stdout is a pipe");
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    (KillOnDrop(child), receiver)
}

/// Kills a child process when it goes out of scope, so that a failed test leaves no shell running.
struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The lines on `lines` until `done` holds for them, for at most 20 s. Returns the lines that came.
fn lines_until(lines: &std::sync::mpsc::Receiver<String>, done: impl Fn(&[String]) -> bool) -> Vec<String> {
    let mut seen = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done(&seen) {
        match lines.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(line) => seen.push(line),
            Err(_) => break,
        }
    }
    seen
}

/// The program that prints in `main` and in a timer (#230): a shell is a program that runs until it is stopped.
const PRINTING_BAR: &str = r#"import "kachel/shell"
import "std/time"

component Bar()
  Text { text = "bar" }
end

pub fn main()
  print("main line")
  time.after(200ms, fn() print("timer line") end)
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {})
end
"#;

/// The output of a running shell (#230): the lines of `print` in `main` and in a timer are on its stdout pipe while it
/// runs, not at its end, and a signal that stops it loses none of them. A shell that holds its output in a buffer until
/// it ends shows neither line while it runs.
fn a_running_shell_prints_its_lines_at_once(backend: &str) {
    let dir = scratch("print", backend);
    fs::write(dir.join("main.kl"), PRINTING_BAR).expect("the program is written");
    let (shell, lines) = shell_with_stdout(&dir, backend, &[]);
    let seen = lines_until(&lines, |seen| {
        seen.iter().any(|line| line == "main line") && seen.iter().any(|line| line == "timer line")
    });
    assert!(
        seen.iter().any(|line| line == "main line") && seen.iter().any(|line| line == "timer line"),
        "{backend}: the lines are not on the pipe while the shell runs: {seen:?}"
    );

    // Stopped by SIGTERM: what was printed is on the pipe, and nothing comes after the stop either.
    let _ = std::process::Command::new("kill").args(["-TERM", &shell.0.id().to_string()]).status();
    let mut shell = shell;
    let _ = shell.0.wait();
    let rest: Vec<String> = lines.try_iter().collect();
    assert!(rest.iter().all(|line| line == "main line" || line == "timer line"), "{backend}: {rest:?}");
}

/// The two notes of the example bar about remembered files that cannot be used are on the stdout of the shell (M10-15):
/// the theme file is cut off, the wallpaper file has no path. The shell runs with the default theme and no picture.
fn the_remembered_files_that_cannot_be_used_are_named(backend: &str) {
    let dir = scratch("broken", backend);
    write_picker_bar(&dir, EXAMPLE_WALLPAPER);
    fs::write(dir.join("main.kl"), EXAMPLE_MAIN).expect("the example main is written");
    let home = dir.join("home");
    let xdg = dir.join("xdg");
    let state = xdg.join("kachel-bar");
    fs::create_dir_all(&state).expect("the state directory is made");
    fs::write(state.join("theme.json"), r#"{"source":"Mat"#).expect("theme.json is written");
    fs::write(state.join("wallpaper.json"), "{}").expect("wallpaper.json is written");
    let env = home_env(&home, &xdg);
    let env: Vec<(&str, &str)> = env.iter().map(|(name, value)| (*name, value.as_str())).collect();
    let (_shell, lines) = shell_with_stdout(&dir, backend, &env);
    let seen = lines_until(&lines, |seen| {
        seen.iter().any(|line| line.starts_with("theme: ")) && seen.iter().any(|line| line.starts_with("wallpaper: "))
    });
    let theme = seen.iter().find(|line| line.starts_with("theme: ")).unwrap_or_else(|| panic!("{backend}: {seen:?}"));
    let wallpaper =
        seen.iter().find(|line| line.starts_with("wallpaper: ")).unwrap_or_else(|| panic!("{backend}: {seen:?}"));
    assert!(theme.contains("kachel-bar/theme.json is not used"), "{backend}: {theme}");
    assert!(wallpaper.contains("kachel-bar/wallpaper.json is not used"), "{backend}: {wallpaper}");
}

/// The package `geo/looks` of the record-type test: it exports the record type `Tone` with the fields `fields`, and the
/// shader function `look`, which paints `colour`.
fn looks_package(fields: &str, colour: &str) -> String {
    format!("pub type Tone = {{{fields}}}\n\npub fn look(input)\n  vec4({colour})\nend\n")
}

/// A bar with a `Counter` whose state the record-type test keeps, a box painted with `Shader(looks.look)`, and `main`
/// that builds a `looks.Tone` with `literal` and reads its field `field`.
fn tone_bar(literal: &str, field: &str) -> String {
    format!(
        "import \"kachel/shell\"\nimport \"geo/looks\"\n\n\
         pub fn first(): float\n  let tone: looks.Tone = {literal}\n  tone.{field}\nend\n\n\
         component Counter()\n  state count = 0\n  Text {{ text = \"counter\" }}\nend\n\n\
         component Bar()\n  Column {{\n    Counter {{}},\n    Box {{ id = \"badge\", width = 40px, height = 20px, \
         paint = [Shader(looks.look)] }},\n  }}\nend\n\n\
         pub fn main()\n  shell.bar({{output = \"HEADLESS-1\", anchor = Top, height = 30px}}, Bar {{}})\nend\n"
    )
}

/// The surfaces of the tree of `shell`, without the states of its components and the frames each surface has presented.
fn without_state(shell: &Shell) -> Json {
    let mut surfaces = shell.call("tree", json!({}))["surfaces"].clone();
    strip_keys(&mut surfaces, &["state", "frames"]);
    surfaces
}

/// Removes the entries named `keys` from every object of `value`, at any depth.
fn strip_keys(value: &mut Json, keys: &[&str]) {
    match value {
        Json::Object(map) => {
            for key in keys {
                map.remove(*key);
            }
            map.values_mut().for_each(|child| strip_keys(child, keys));
        }
        Json::Array(items) => items.iter_mut().for_each(|child| strip_keys(child, keys)),
        _ => {}
    }
}

/// The first diagnostic that `kachel check --json` gives for the project in `dir`, checked from `dir` as the shell is
/// (its files are named as `./main.kl`).
fn check_first(dir: &Path) -> Json {
    let output = common::kachel().current_dir(dir).args(["check", "--json", "."]).output().expect("kachel check runs");
    let answer: Json = serde_json::from_slice(&output.stdout).expect("kachel check prints JSON");
    answer["diagnostics"][0].clone()
}

/// A field of an exported record type that is renamed in its package only is refused by the reload with the code and
/// the place that `kachel check` gives; the importer adapted, the reload goes through and the tree is that of a fresh
/// start; and an edit of the body of the shader function reloads (ADR 0034, ADR 0083, ADR 0097).
fn a_renamed_field_of_an_imported_type_is_refused_like_check_and_then_reloads(backend: &str) {
    let dir = scratch("kachel_record", backend);
    fs::create_dir_all(dir.join("geo/looks")).expect("the package directory");
    let red = looks_package("red: float, green: float, blue: float", "1.0, 0.0, 0.0, 1.0");
    fs::write(dir.join("geo/looks/looks.kl"), &red).expect("the package is written");
    let shell = Shell::start(&dir, &tone_bar("{red = 1.0, green = 0.0, blue = 0.0}", "red"), backend);
    shell.call("state.set", json!({"path": "Bar/Counter", "name": "count", "value": 2}));
    let red_look = screenshot(&shell, "red");

    // (a) the package renames `red` to `r`; `main` still reads `red`, so the reload is refused.
    let renamed = looks_package("r: float, green: float, blue: float", "1.0, 0.0, 0.0, 1.0");
    fs::write(dir.join("geo/looks/looks.kl"), &renamed).expect("the package is edited");
    shell.wait_for(|| shell.status()["pending"] == true, "the edit is seen");
    shell.call("clock.advance", json!({"by": 100}));
    shell.wait_for(|| shell.status()["ok"] == false, "the check reports the error");
    let status = shell.status();
    assert_eq!(status["generation"], 1, "the running version stays: {status}");
    let expected = check_first(&dir);
    let reported = &status["diagnostics"][0];
    assert_eq!(reported["code"], expected["code"], "the same code as kachel check: {status}");
    assert_eq!(reported["file"], expected["file"], "the same file as kachel check: {status}");
    assert_eq!(reported["span"], expected["span"], "the same place as kachel check: {status}");

    // (b) `main` reads `r`: the reload goes through, and the tree is that of a freshly started shell.
    shell.reload_after(&tone_bar("{r = 1.0, green = 0.0, blue = 0.0}", "r"));
    let status = shell.status();
    assert_eq!(status["ok"], true, "{status}");
    assert_eq!(status["generation"], 2, "{status}");
    let fresh_dir = scratch("kachel_record_fresh", backend);
    fs::create_dir_all(fresh_dir.join("geo/looks")).expect("the package directory");
    fs::write(fresh_dir.join("geo/looks/looks.kl"), &renamed).expect("the package is written");
    let fresh = Shell::start(&fresh_dir, &tone_bar("{r = 1.0, green = 0.0, blue = 0.0}", "r"), backend);
    // The reloaded shell keeps its count of 2 and the fresh one starts at 0: the states are left out of the comparison,
    // as are the frames the bars have presented, which are not part of the tree's content.
    assert_eq!(without_state(&shell), without_state(&fresh), "{backend}: the tree is that of a fresh start");

    // (c) the body of the shader function changes: the reload goes through and the new look is shown.
    let green = looks_package("r: float, green: float, blue: float", "0.0, 1.0, 0.0, 1.0");
    fs::write(dir.join("geo/looks/looks.kl"), &green).expect("the package is edited");
    shell.reload();
    shell.wait_for(|| screenshot(&shell, "green") != red_look, "the new look is shown");
    let status = shell.status();
    assert_eq!(status["ok"], true, "{status}");
    assert_eq!(status["generation"], 3, "{status}");
    assert_eq!(shell.state("Bar/Counter", "count"), json!(2), "the state is kept");
}
