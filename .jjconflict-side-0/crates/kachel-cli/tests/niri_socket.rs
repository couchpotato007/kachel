//! The socket backend of `kachel/niri` (ADR 0029) against a mock niri: a Unix socket that speaks niri's JSON lines, with the
//! request and event types of niri-ipc. The runs use `--fake time=FILE` with a short `until`, so a retry is virtual and a run
//! ends. Every blocking read of the mock has a timeout, and a run that does not end within 30s is killed and fails the test.
//! Each test runs on both backends (ADR 0049): the mock gives each run its own socket and log.

mod common;

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use common::PROGRAM_BACKENDS;
use niri_ipc::{Action, LayoutSwitchTarget, Request, WorkspaceReferenceArg};

const RUN_LIMIT: Duration = Duration::from_secs(30);

/// Two workspaces of one output; the second one is active.
const WORKSPACES: &str = r#"{"WorkspacesChanged": {"workspaces": [
  {"id": 3, "idx": 1, "name": null, "output": "DP-1", "is_urgent": false, "is_active": false, "is_focused": false, "active_window_id": null},
  {"id": 4, "idx": 2, "name": null, "output": "DP-1", "is_urgent": false, "is_active": true, "is_focused": false, "active_window_id": null}
]}}"#;

const WINDOWS: &str = r#"{"WindowsChanged": {"windows": []}}"#;

/// Prints the focus of both workspaces now, and again after a second (the events of the stream arrive before that).
const PROGRAM: &str = r#"import "kachel/niri"
import "std/time"

pub fn main()
  print(show(niri.workspaces[0].is_focused))
  print(show(niri.workspaces[1].is_focused))
  time.after(1s, fn()
    print(show(niri.workspaces[0].is_focused))
    print(show(niri.workspaces[1].is_focused))
  end)
end
"#;

const CLOCK: &str = r#"{"start": "2026-12-19T12:00:00Z", "until": "2026-12-19T12:00:05Z"}"#;

/// A directory of one test on one backend, under the target's temporary directory. The socket's path is kept short (a Unix
/// socket path has a length limit), so the child runs with a name relative to the directory.
fn test_dir(name: &str, backend: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("ns-{name}-{backend}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a directory");
    fs::write(dir.join("clock.json"), CLOCK).expect("the clock is written");
    dir
}

/// The mock niri. It serves every connection until it is dropped: an event stream gets the `Handled` reply, the lines of
/// the script, and is closed (so the backend sees the connection end); outputs get an empty map; actions are accepted.
/// Every request line is recorded.
struct Mock {
    stop: Arc<AtomicBool>,
    requests: Arc<Mutex<Vec<String>>>,
    thread: Option<JoinHandle<()>>,
}

/// The `Outputs` answers of a mock, and how many were given: each request gets the next one, and the last one repeats.
type Answers = Mutex<(Vec<String>, usize)>;

impl Mock {
    fn start(socket: &Path, stream_lines: Vec<String>) -> Mock {
        Mock::with_outputs(socket, stream_lines, Vec::new())
    }

    /// A mock whose `Outputs` requests get `outputs` in turn (each one a JSON map of the outputs); with none, they get
    /// the empty map.
    fn with_outputs(socket: &Path, stream_lines: Vec<String>, outputs: Vec<String>) -> Mock {
        Mock::with_replies(socket, stream_lines, outputs, Vec::new())
    }

    /// A mock whose `Outputs` requests get `outputs` in turn, and whose `Output` requests (the changes of a monitor)
    /// get `replies` in turn, each one a whole reply line; with none, a change is applied.
    fn with_replies(socket: &Path, stream_lines: Vec<String>, outputs: Vec<String>, replies: Vec<String>) -> Mock {
        let listener = UnixListener::bind(socket).expect("the mock binds its socket");
        listener.set_nonblocking(true).expect("the mock listens without blocking");
        let stop = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let answers = Arc::new(Mutex::new((outputs, 0)));
        let changes = Arc::new(Mutex::new((replies, 0)));
        let (stop_thread, requests_thread) = (Arc::clone(&stop), Arc::clone(&requests));
        let thread = thread::spawn(move || {
            let deadline = Instant::now() + RUN_LIMIT;
            while !stop_thread.load(Ordering::SeqCst) && Instant::now() < deadline {
                match listener.accept() {
                    Ok((stream, _)) => serve(stream, &stream_lines, &requests_thread, &answers, &changes),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(5)),
                    Err(e) => panic!("the mock cannot accept: {e}"),
                }
            }
        });
        Mock { stop, requests, thread: Some(thread) }
    }

    /// The request lines received so far, in order.
    fn requests(&self) -> Vec<String> {
        self.requests.lock().expect("the log is not poisoned").clone()
    }
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Answers one connection: one request line, then the reply (and the script, for an event stream).
fn serve(
    mut stream: UnixStream,
    stream_lines: &[String],
    requests: &Mutex<Vec<String>>,
    answers: &Answers,
    changes: &Answers,
) {
    stream.set_nonblocking(false).expect("a blocking connection");
    stream.set_read_timeout(Some(Duration::from_secs(5))).expect("a read timeout");
    let mut line = String::new();
    let read = BufReader::new(stream.try_clone().expect("a clone of the connection")).read_line(&mut line);
    if read.unwrap_or(0) == 0 {
        return;
    }
    let text = line.trim_end().to_string();
    requests.lock().expect("the log is not poisoned").push(text.clone());
    let request: Request = serde_json::from_str(&text).expect("the request is niri's JSON");
    let mut reply = String::new();
    match request {
        Request::EventStream => {
            reply.push_str("{\"Ok\": \"Handled\"}\n");
            for script in stream_lines {
                reply.push_str(script);
                reply.push('\n');
            }
        }
        Request::Outputs => reply.push_str(&format!("{{\"Ok\": {{\"Outputs\": {}}}}}\n", next_answer(answers, "{}"))),
        Request::Output { .. } => reply.push_str(&format!("{}\n", next_answer(changes, APPLIED))),
        Request::Action(_) => reply.push_str("{\"Ok\": \"Handled\"}\n"),
        _ => reply.push_str("{\"Err\": \"not part of this mock\"}\n"),
    }
    stream.write_all(reply.as_bytes()).expect("the reply is written");
}

/// The initial state of the mock: the two workspaces and no windows.
fn initial_state() -> Vec<String> {
    vec![WORKSPACES.replace('\n', " "), WINDOWS.to_string()]
}

/// The reply of niri to a change that is applied, and to one for a monitor it does not have.
const APPLIED: &str = r#"{"Ok": {"OutputConfigChanged": "Applied"}}"#;
const OUTPUT_MISSING: &str = r#"{"Ok": {"OutputConfigChanged": "OutputWasMissing"}}"#;

/// The next answer of the mock: the last one repeats, and `default` is given when there is none.
fn next_answer(answers: &Answers, default: &str) -> String {
    let mut guard = answers.lock().expect("the answers are not poisoned");
    let (list, given) = &mut *guard;
    let answer = if list.is_empty() { default.to_string() } else { list[(*given).min(list.len() - 1)].clone() };
    *given += 1;
    answer
}

/// The outputs of niri with DP-1 on (a logical size) or off (no logical size, as niri reports a monitor that is off).
fn dp1_outputs(on: bool) -> String {
    let logical = if on {
        r#"{"x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "transform": "Normal"}"#
    } else {
        "null"
    };
    let fields = concat!(
        r#""name": "DP-1", "make": "Acme", "model": "One", "#,
        r#""modes": [], "current_mode": null, "is_custom_mode": false, "#,
        r#""vrr_supported": false, "vrr_enabled": false"#,
    );
    format!(r#"{{"DP-1": {{{fields}, "logical": {logical}}}}}"#)
}

/// The fake file with the same two workspaces, and `events` as its script.
fn fake_file(events: &str) -> String {
    format!(
        r#"{{"outputs": {{}},
  "workspaces": [
    {{"id": 3, "idx": 1, "name": null, "output": "DP-1", "is_urgent": false, "is_active": false, "is_focused": false, "active_window_id": null}},
    {{"id": 4, "idx": 2, "name": null, "output": "DP-1", "is_urgent": false, "is_active": true, "is_focused": false, "active_window_id": null}}
  ],
  "windows": [],
  "events": [{events}]}}"#
    )
}

/// The result of one run: its exit status and its output.
struct Run {
    status: ExitStatus,
    stdout: String,
    stderr: String,
}

/// Runs `kachel` in `dir` with `args` (the subcommand first), and `NIRI_SOCKET` set to `socket` when given. The run is killed
/// after RUN_LIMIT.
fn kachel(dir: &Path, args: &[&str], socket: Option<&str>) -> Run {
    let stdout = dir.join("stdout.txt");
    let stderr = dir.join("stderr.txt");
    let mut command = Command::new(env!("CARGO_BIN_EXE_kachel"));
    command.env("VK_ICD_FILENAMES", common::lavapipe_icd());
    command
        .args(args)
        .current_dir(dir)
        .env_remove("NIRI_SOCKET")
        // The outputs would come from the display of the session the tests run in, not from the mock (ADR 0032).
        .env_remove("WAYLAND_DISPLAY")
        .stdout(Stdio::from(File::create(&stdout).expect("stdout is a file")))
        .stderr(Stdio::from(File::create(&stderr).expect("stderr is a file")));
    if let Some(socket) = socket {
        command.env("NIRI_SOCKET", socket);
    }
    let mut child: Child = command.spawn().expect("kachel runs");
    let deadline = Instant::now() + RUN_LIMIT;
    let status = loop {
        if let Some(status) = child.try_wait().expect("the child can be polled") {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the run did not end within {RUN_LIMIT:?}");
        }
        thread::sleep(Duration::from_millis(10));
    };
    Run {
        status,
        stdout: fs::read_to_string(&stdout).expect("stdout is read"),
        stderr: fs::read_to_string(&stderr).expect("stderr is read"),
    }
}

#[test]
fn the_initial_state_and_the_events_of_the_socket_match_the_fake() {
    for backend in PROGRAM_BACKENDS {
        let dir = test_dir("events", backend);
        let flag = format!("--backend={backend}");
        fs::write(dir.join("main.kl"), PROGRAM).expect("the program is written");
        fs::write(
            dir.join("fake.json"),
            fake_file(r#"{"after_ms": 500, "event": {"WorkspaceActivated": {"id": 3, "focused": true}}}"#),
        )
        .expect("the fake is written");
        let mut stream = initial_state();
        stream.push(r#"{"WorkspaceActivated": {"id": 3, "focused": true}}"#.to_string());
        let mock = Mock::start(&dir.join("s.sock"), stream);

        let real = kachel(&dir, &["run", &flag, "--fake", "time=clock.json", "main.kl"], Some("s.sock"));
        let fake =
            kachel(&dir, &["run", &flag, "--fake", "time=clock.json", "--fake", "niri=fake.json", "main.kl"], None);
        drop(mock);

        assert!(real.status.success(), "{backend}: the run succeeds: {}", real.stderr);
        assert!(fake.status.success(), "{backend}: the fake run succeeds: {}", fake.stderr);
        // Before the event: workspace 3 is not focused. The event focuses it, and the callback reads that a second later.
        assert_eq!(real.stdout, "false\nfalse\ntrue\nfalse\n", "{backend}");
        assert_eq!(real.stdout, fake.stdout, "{backend}: the socket and the fake give the same output");
    }
}

#[test]
fn an_action_is_sent_to_niri_in_its_own_format() {
    for backend in PROGRAM_BACKENDS {
        let dir = test_dir("action", backend);
        let flag = format!("--backend={backend}");
        fs::write(dir.join("main.kl"), "import \"kachel/niri\"\n\npub fn main()\n  niri.focus_workspace(3)\nend\n")
            .expect("the program is written");
        let mock = Mock::start(&dir.join("s.sock"), initial_state());

        let result = kachel(&dir, &["run", &flag, "--fake", "time=clock.json", "main.kl"], Some("s.sock"));
        let requests = mock.requests();
        drop(mock);

        assert!(result.status.success(), "{backend}: the run succeeds: {}", result.stderr);
        let action = requests
            .iter()
            .find(|line| line.contains("Action"))
            .unwrap_or_else(|| panic!("{backend}: niri received no action: {requests:?}"));
        let parsed: Request = serde_json::from_str(action).expect("the request is niri's JSON");
        assert!(
            matches!(parsed, Request::Action(Action::FocusWorkspace { reference: WorkspaceReferenceArg::Id(3) })),
            "{backend}: the action is focus workspace 3: {action}"
        );
        assert!(!result.stderr.contains("[W0005]"), "{backend}: the action was taken: {}", result.stderr);
    }
}

#[test]
fn a_spawn_is_sent_to_niri_as_a_spawn_action() {
    for backend in PROGRAM_BACKENDS {
        let dir = test_dir("spawn", backend);
        let flag = format!("--backend={backend}");
        fs::write(
            dir.join("main.kl"),
            "import \"kachel/niri\"\n\npub fn main()\n  niri.spawn([\"foot\", \"-e\", \"htop\"])\nend\n",
        )
        .expect("the program is written");
        let mock = Mock::start(&dir.join("s.sock"), initial_state());

        let result = kachel(&dir, &["run", &flag, "--fake", "time=clock.json", "main.kl"], Some("s.sock"));
        let requests = mock.requests();
        drop(mock);

        assert!(result.status.success(), "{backend}: the run succeeds: {}", result.stderr);
        let action = requests
            .iter()
            .find(|line| line.contains("Action"))
            .unwrap_or_else(|| panic!("{backend}: niri received no action: {requests:?}"));
        let parsed: Request = serde_json::from_str(action).expect("the request is niri's JSON");
        assert!(
            matches!(&parsed, Request::Action(Action::Spawn { command }) if command == &["foot", "-e", "htop"]),
            "{backend}: the action is a spawn of the argv: {action}"
        );
        assert!(!result.stderr.contains("[W0005]"), "{backend}: the action was taken: {}", result.stderr);
    }
}

#[test]
fn a_lost_connection_is_reported_and_retried() {
    for backend in PROGRAM_BACKENDS {
        let dir = test_dir("lost", backend);
        let flag = format!("--backend={backend}");
        fs::write(dir.join("main.kl"), PROGRAM).expect("the program is written");
        // The mock ends every event stream after its state, so the backend sees a lost connection and retries.
        let mock = Mock::start(&dir.join("s.sock"), initial_state());

        let result = kachel(&dir, &["run", &flag, "--fake", "time=clock.json", "main.kl"], Some("s.sock"));
        let streams = mock.requests().iter().filter(|line| line.contains("EventStream")).count();
        drop(mock);

        assert!(result.status.success(), "{backend}: the run succeeds: {}", result.stderr);
        assert!(result.stderr.contains("[W0004]"), "{backend}: the loss is reported: {}", result.stderr);
        assert!(result.stderr.contains("is lost"), "{backend}: the message names the loss: {}", result.stderr);
        assert!(streams >= 2, "{backend}: the connection is made again after the retry: {streams} event streams");
    }
}

#[test]
fn a_missing_socket_is_reported_and_retried_without_a_panic() {
    for backend in PROGRAM_BACKENDS {
        let dir = test_dir("missing", backend);
        let flag = format!("--backend={backend}");
        fs::write(
            dir.join("main.kl"),
            "import \"kachel/niri\"\n\npub fn main()\n  print(show(len(niri.workspaces)))\nend\n",
        )
        .expect("the program is written");

        let result = kachel(&dir, &["run", &flag, "--fake", "time=clock.json", "main.kl"], Some("nothing-here.sock"));

        assert!(result.status.success(), "{backend}: the run succeeds: {}", result.stderr);
        assert!(
            result.stderr.contains("warning[W0004]: niri: cannot connect to $NIRI_SOCKET (nothing-here.sock)"),
            "{backend}: the missing socket is reported: {}",
            result.stderr
        );
        assert_eq!(result.stderr.matches("[W0004]").count(), 1, "{backend}: one warning per outage: {}", result.stderr);
        assert!(!result.stderr.contains("panicked"), "{backend}: no panic: {}", result.stderr);
    }
}

#[test]
fn events_that_cannot_be_applied_are_skipped_with_a_warning() {
    for backend in PROGRAM_BACKENDS {
        let dir = test_dir("skipped", backend);
        let flag = format!("--backend={backend}");
        fs::write(dir.join("main.kl"), PROGRAM).expect("the program is written");
        let mut stream = initial_state();
        stream.push("this is not an event".to_string());
        stream.push(r#"{"WindowClosed": {"id": 99}}"#.to_string());
        let mock = Mock::start(&dir.join("s.sock"), stream);

        let result = kachel(&dir, &["run", &flag, "--fake", "time=clock.json", "main.kl"], Some("s.sock"));
        drop(mock);

        assert!(result.status.success(), "{backend}: the run succeeds: {}", result.stderr);
        assert!(result.stderr.contains("[W0006]"), "{backend}: the events are reported: {}", result.stderr);
        assert_eq!(result.stdout, "false\nfalse\nfalse\nfalse\n", "{backend}: the state is kept");
    }
}

/// The Workspaces component of the render golden (`tests/golden/render/services_advance`).
const COMPONENT: &str = r#"import "kachel/niri"
import "std/array"

component Workspaces({output})
  Row { gap = 6px,
    for ws in niri.workspaces |> array.filter(fn(w) w.output == output end) key ws.id do
      Text {
        text = "{ws.idx}",
        on_click = fn() niri.focus_workspace(ws.id) end,
        padding = 4px, radius = 4px, color = #ffffff, paint = [Fill(if ws.is_focused then #5e81ac else #333333 end)],
      }
    end,
  }
end
"#;

#[test]
fn the_workspaces_component_renders_the_same_from_the_socket_as_from_the_fake() {
    for backend in PROGRAM_BACKENDS {
        let dir = test_dir("render", backend);
        let flag = format!("--backend={backend}");
        fs::write(dir.join("main.kl"), COMPONENT).expect("the component is written");
        fs::write(dir.join("fake.json"), fake_file("")).expect("the fake is written");
        let mock = Mock::start(&dir.join("s.sock"), initial_state());
        let args = [
            "render",
            flag.as_str(),
            "main.kl",
            "--component",
            "Workspaces",
            "--props",
            r#"{"output":"DP-1"}"#,
            "--size",
            "200x40",
            "--out",
            "out.png",
        ];

        let real = kachel(&dir, &args, Some("s.sock"));
        let real_scene = fs::read_to_string(dir.join("out.json")).expect("the scene of the socket run is written");
        let mut fake_args = args.to_vec();
        fake_args.extend(["--fake", "niri=fake.json"]);
        let fake = kachel(&dir, &fake_args, None);
        let fake_scene = fs::read_to_string(dir.join("out.json")).expect("the scene of the fake run is written");
        drop(mock);

        assert!(real.status.success(), "{backend}: the socket render succeeds: {}", real.stderr);
        assert!(fake.status.success(), "{backend}: the fake render succeeds: {}", fake.stderr);
        assert_eq!(real_scene, fake_scene, "{backend}: the scenes are the same");
        assert!(real_scene.contains("\"on_click\""), "{backend}: the buttons are in the scene: {real_scene}");
    }
}

/// Prints the monitors and the outputs now, and again after a second: `on` or `off` for the first monitor, then the
/// number of monitors and the number of outputs (`niri.outputs` lists the monitors that are on).
const MONITORS_PROGRAM: &str = r#"import "kachel/niri"
import "std/option"
import "std/time"

fn describe(): string
  let on = if option.is_some(niri.monitors[0].output) then "on" else "off" end
  "{on}/{len(niri.monitors)}/{len(niri.outputs)}"
end

pub fn main()
  print(describe())
  time.after(1s, fn() print(describe()) end)
end
"#;

/// The `Outputs` requests of the first connection. The mock ends its event stream after the script, so the backend
/// loses the connection, connects again and asks for the outputs again: those requests are not counted.
fn outputs_requests(mock: &Mock) -> usize {
    let mut streams = 0;
    let mut outputs = 0;
    for line in mock.requests() {
        if line.contains("EventStream") {
            streams += 1;
            if streams == 2 {
                break;
            }
        } else if line.contains("Outputs") {
            outputs += 1;
        }
    }
    outputs
}

#[test]
fn a_loaded_configuration_asks_niri_for_the_outputs_again() {
    for backend in PROGRAM_BACKENDS {
        let dir = test_dir("loaded", backend);
        let flag = format!("--backend={backend}");
        fs::write(dir.join("main.kl"), MONITORS_PROGRAM).expect("the program is written");
        // DP-1 is on when the program starts; the configuration loads after that, and by then DP-1 is off.
        let mut stream = initial_state();
        stream.push(r#"{"ConfigLoaded": {"failed": false}}"#.to_string());
        let mock = Mock::with_outputs(&dir.join("s.sock"), stream, vec![dp1_outputs(true), dp1_outputs(false)]);

        let result = kachel(&dir, &["run", &flag, "--fake", "time=clock.json", "main.kl"], Some("s.sock"));
        let requests = outputs_requests(&mock);
        drop(mock);

        assert!(result.status.success(), "{backend}: the run succeeds: {}", result.stderr);
        assert_eq!(requests, 2, "{backend}: one request at the start and one for the loaded configuration");
        assert_eq!(result.stdout, "on/1/1\noff/1/0\n", "{backend}: the monitors before and after the change");
    }
}

#[test]
fn a_configuration_that_failed_to_load_asks_for_nothing() {
    for backend in PROGRAM_BACKENDS {
        let dir = test_dir("failed", backend);
        let flag = format!("--backend={backend}");
        fs::write(dir.join("main.kl"), MONITORS_PROGRAM).expect("the program is written");
        let mut stream = initial_state();
        stream.push(r#"{"ConfigLoaded": {"failed": true}}"#.to_string());
        let mock = Mock::with_outputs(&dir.join("s.sock"), stream, vec![dp1_outputs(true), dp1_outputs(false)]);

        let result = kachel(&dir, &["run", &flag, "--fake", "time=clock.json", "main.kl"], Some("s.sock"));
        let requests = outputs_requests(&mock);
        drop(mock);

        assert!(result.status.success(), "{backend}: the run succeeds: {}", result.stderr);
        assert_eq!(requests, 1, "{backend}: only the request at the start is sent");
    }
}

#[test]
fn several_changes_in_a_row_end_with_the_last_answer() {
    for backend in PROGRAM_BACKENDS {
        let dir = test_dir("changes", backend);
        let flag = format!("--backend={backend}");
        fs::write(dir.join("main.kl"), MONITORS_PROGRAM).expect("the program is written");
        // Three workspace changes: each one may ask niri again, but the requests do not run at the same time, so at
        // most three follow the request at the start. Every answer after the first is DP-1 off.
        let mut stream = initial_state();
        stream.push(WORKSPACES.replace('\n', " "));
        stream.push(WORKSPACES.replace('\n', " "));
        let mock = Mock::with_outputs(&dir.join("s.sock"), stream, vec![dp1_outputs(true), dp1_outputs(false)]);

        let result = kachel(&dir, &["run", &flag, "--fake", "time=clock.json", "main.kl"], Some("s.sock"));
        let requests = outputs_requests(&mock);
        drop(mock);

        assert!(result.status.success(), "{backend}: the run succeeds: {}", result.stderr);
        assert!((1..=4).contains(&requests), "{backend}: the start and at most three changes ask: {requests} requests");
        assert!(
            result.stdout.ends_with("off/1/0\n"),
            "{backend}: the last answer is what the end sees: {}",
            result.stdout
        );
    }
}

/// DP-1 on at 0,0 with the modes 1920x1080 (preferred) and 1280x720, and VRR: what the changes below need.
fn dp1_capable() -> String {
    concat!(
        r#"{"DP-1": {"name": "DP-1", "make": "Acme", "model": "One", "serial": null, "physical_size": null, "#,
        r#""modes": [{"width": 1920, "height": 1080, "refresh_rate": 60000, "is_preferred": true}, "#,
        r#"{"width": 1280, "height": 720, "refresh_rate": 60000, "is_preferred": false}], "#,
        r#""current_mode": 0, "is_custom_mode": false, "vrr_supported": true, "vrr_enabled": false, "#,
        r#""logical": {"x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "transform": "Normal"}}}"#,
    )
    .to_string()
}

/// One call of `change_monitor` on DP-1 with the list `CHANGES`; its callback prints `change: ` and the answer.
const CHANGE_PROGRAM: &str = r#"import "kachel/niri"

fn told(label: string): fn(Result[(), string]) -> ()
  fn(r: Result[(), string])
    match r
      Ok(_) => print("{label}: ok")
      Err(e) => print("{label}: {e}")
    end
  end
end

pub fn main()
  niri.change_monitor("DP-1", CHANGES, told("change"))
end
"#;

/// The changes of a run that reached niri: the requests for a change of a monitor, in the order they were sent.
fn change_requests(mock: &Mock) -> Vec<String> {
    mock.requests().into_iter().filter(|line| line.starts_with("{\"Output\":")).collect()
}

/// Asserts that `actual` is the JSON of `expected`, however its keys are ordered.
fn same_json(actual: &str, expected: &str, what: &str) {
    let actual: serde_json::Value = serde_json::from_str(actual).expect("the request is JSON");
    let expected: serde_json::Value = serde_json::from_str(expected).expect("the expectation is JSON");
    assert_eq!(actual, expected, "{what}");
}

#[test]
fn a_list_of_four_changes_is_sent_in_order_as_niri_json() {
    for backend in PROGRAM_BACKENDS {
        let dir = test_dir("four", backend);
        let flag = format!("--backend={backend}");
        let changes = "[niri.SetMode({width = 1280, height = 720, refresh = 60.0, preferred = false}), \
             niri.SetScale(1.5), niri.MoveTo(10, 20), niri.SetVrr(true)]";
        fs::write(dir.join("main.kl"), CHANGE_PROGRAM.replace("CHANGES", changes)).expect("the program is written");
        let mock = Mock::with_outputs(&dir.join("s.sock"), initial_state(), vec![dp1_capable()]);

        let result = kachel(&dir, &["run", &flag, "--fake", "time=clock.json", "main.kl"], Some("s.sock"));
        let requests = change_requests(&mock);
        drop(mock);

        assert!(result.status.success(), "{backend}: the run succeeds: {}", result.stderr);
        assert_eq!(result.stdout, "change: ok\n", "{backend}: the callback prints ok");
        let expected = [
            concat!(
                r#"{"Output": {"output": "DP-1", "action": {"Mode": {"mode": {"Specific": "#,
                r#"{"width": 1280, "height": 720, "refresh": 60.0}}}}}}"#,
            ),
            r#"{"Output": {"output": "DP-1", "action": {"Scale": {"scale": {"Specific": 1.5}}}}}"#,
            r#"{"Output": {"output": "DP-1", "action": {"Position": {"position": {"Specific": {"x": 10, "y": 20}}}}}}"#,
            r#"{"Output": {"output": "DP-1", "action": {"Vrr": {"vrr": {"vrr": true, "on_demand": false}}}}}"#,
        ];
        assert_eq!(requests.len(), expected.len(), "{backend}: four requests: {requests:?}");
        for (actual, expected) in requests.iter().zip(expected) {
            same_json(actual, expected, &format!("{backend}: the request is niri's JSON"));
        }
    }
}

#[test]
fn a_refused_change_ends_the_list_and_the_callback_gets_the_error() {
    for backend in PROGRAM_BACKENDS {
        let dir = test_dir("refused", backend);
        let flag = format!("--backend={backend}");
        fs::write(
            dir.join("main.kl"),
            CHANGE_PROGRAM.replace("CHANGES", "[niri.SetScale(1.5), niri.SetScale(2.0), niri.SetScale(3.0)]"),
        )
        .expect("the program is written");
        // The second change is refused by niri, so the third one is not sent.
        let replies = vec![APPLIED.to_string(), r#"{"Err": "no"}"#.to_string()];
        let mock = Mock::with_replies(&dir.join("s.sock"), initial_state(), vec![dp1_capable()], replies);

        let result = kachel(&dir, &["run", &flag, "--fake", "time=clock.json", "main.kl"], Some("s.sock"));
        let requests = change_requests(&mock);
        drop(mock);

        assert!(result.status.success(), "{backend}: the run succeeds: {}", result.stderr);
        assert_eq!(requests.len(), 2, "{backend}: the third change is not sent: {requests:?}");
        assert_eq!(
            result.stdout, "change: niri: the change was refused: no\n",
            "{backend}: the callback gets niri's refusal"
        );
    }
}

#[test]
fn a_monitor_that_niri_reports_as_missing_gives_an_error_and_no_panic() {
    for backend in PROGRAM_BACKENDS {
        let dir = test_dir("missing_reply", backend);
        let flag = format!("--backend={backend}");
        fs::write(dir.join("main.kl"), CHANGE_PROGRAM.replace("CHANGES", "[niri.SetScale(1.5)]"))
            .expect("the program is written");
        let mock = Mock::with_replies(
            &dir.join("s.sock"),
            initial_state(),
            vec![dp1_capable()],
            vec![OUTPUT_MISSING.to_string()],
        );

        let result = kachel(&dir, &["run", &flag, "--fake", "time=clock.json", "main.kl"], Some("s.sock"));
        drop(mock);

        assert_eq!(result.status.code(), Some(0), "{backend}: the run ends with 0: {}", result.stderr);
        assert_eq!(
            result.stdout, "change: niri: no monitor `DP-1` is connected\n",
            "{backend}: the callback gets the missing monitor"
        );
        assert!(!result.stderr.contains("panicked"), "{backend}: no panic: {}", result.stderr);
    }
}

#[test]
fn a_monitor_that_is_not_listed_by_niri_is_not_sent_at_all() {
    for backend in PROGRAM_BACKENDS {
        let dir = test_dir("unlisted", backend);
        let flag = format!("--backend={backend}");
        fs::write(dir.join("main.kl"), CHANGE_PROGRAM.replace("CHANGES", "[niri.SetScale(1.5)]"))
            .expect("the program is written");
        // The outputs are the empty map: DP-1 is not connected, and niri is not asked for the change.
        let mock = Mock::start(&dir.join("s.sock"), initial_state());

        let result = kachel(&dir, &["run", &flag, "--fake", "time=clock.json", "main.kl"], Some("s.sock"));
        let requests = change_requests(&mock);
        drop(mock);

        assert_eq!(result.status.code(), Some(0), "{backend}: the run ends with 0: {}", result.stderr);
        assert!(requests.is_empty(), "{backend}: no change is sent: {requests:?}");
        assert_eq!(
            result.stdout, "change: niri: no monitor `DP-1` is connected\n",
            "{backend}: the callback gets the missing monitor"
        );
    }
}

#[test]
fn without_a_socket_the_callback_gets_an_error_and_the_run_ends_with_0() {
    for backend in PROGRAM_BACKENDS {
        let dir = test_dir("nosocket", backend);
        let flag = format!("--backend={backend}");
        fs::write(dir.join("main.kl"), CHANGE_PROGRAM.replace("CHANGES", "[niri.SetScale(1.5)]"))
            .expect("the program is written");

        let result = kachel(&dir, &["run", &flag, "--fake", "time=clock.json", "main.kl"], None);

        assert_eq!(result.status.code(), Some(0), "{backend}: the run ends with 0: {}", result.stderr);
        assert_eq!(
            result.stdout, "change: niri: `NIRI_SOCKET` is not set\n",
            "{backend}: the callback gets the missing socket"
        );
    }
}

#[test]
fn after_a_change_the_program_sees_a_later_answer_of_the_outputs() {
    for backend in PROGRAM_BACKENDS {
        let dir = test_dir("after", backend);
        let flag = format!("--backend={backend}");
        fs::write(
            dir.join("main.kl"),
            r#"import "kachel/niri"
import "std/option"
import "std/time"

fn describe(): string
  let on = if option.is_some(niri.monitors[0].output) then "on" else "off" end
  "{on}/{len(niri.monitors)}/{len(niri.outputs)}"
end

pub fn main()
  print(describe())
  niri.change_monitor("DP-1", [niri.SetScale(1.5)], fn(r: Result[(), string]) print("answered") end)
  time.after(2s, fn() print(describe()) end)
end
"#,
        )
        .expect("the program is written");
        // DP-1 is on at the start; the answer after the change says it is off, and that is what the program sees.
        let mock =
            Mock::with_outputs(&dir.join("s.sock"), initial_state(), vec![dp1_outputs(true), dp1_outputs(false)]);

        let result = kachel(&dir, &["run", &flag, "--fake", "time=clock.json", "main.kl"], Some("s.sock"));
        drop(mock);

        assert!(result.status.success(), "{backend}: the run succeeds: {}", result.stderr);
        assert_eq!(result.stdout, "on/1/1\nanswered\noff/1/0\n", "{backend}: the monitors before and after the change");
    }
}

#[test]
fn two_calls_in_a_row_send_the_changes_of_the_second_after_all_of_the_first() {
    for backend in PROGRAM_BACKENDS {
        let dir = test_dir("two_calls", backend);
        let flag = format!("--backend={backend}");
        fs::write(
            dir.join("main.kl"),
            r#"import "kachel/niri"

fn told(label: string): fn(Result[(), string]) -> ()
  fn(r: Result[(), string])
    match r
      Ok(_) => print("{label}: ok")
      Err(e) => print("{label}: {e}")
    end
  end
end

pub fn main()
  niri.change_monitor("DP-1", [niri.SetScale(1.5), niri.SetScale(2.0)], told("first"))
  niri.change_monitor("DP-1", [niri.SetScale(1.25), niri.SetScale(3.0)], told("second"))
end
"#,
        )
        .expect("the program is written");
        let mock = Mock::with_outputs(&dir.join("s.sock"), initial_state(), vec![dp1_capable()]);

        let result = kachel(&dir, &["run", &flag, "--fake", "time=clock.json", "main.kl"], Some("s.sock"));
        let requests = change_requests(&mock);
        drop(mock);

        assert!(result.status.success(), "{backend}: the run succeeds: {}", result.stderr);
        assert_eq!(result.stdout, "first: ok\nsecond: ok\n", "{backend}: both callbacks get ok");
        let scales = [1.5, 2.0, 1.25, 3.0];
        assert_eq!(requests.len(), scales.len(), "{backend}: four requests: {requests:?}");
        for (actual, scale) in requests.iter().zip(scales) {
            let prefix = format!(
                "{{\"Output\": {{\"output\": \"DP-1\", \"action\": {{\"Scale\": {{\"scale\": {{\"Specific\": {scale:?}"
            );
            let expected = prefix + "}}}}}";
            same_json(actual, &expected, &format!("{backend}: the scales come in the order of the calls"));
        }
    }
}

/// The package `monitors` of `examples/bar`: Keep is chosen before niri refuses the change. Nothing goes back then, and the
/// editor shows and writes what niri has, not the arrangement that was wanted.
#[test]
fn a_refusal_after_keep_leaves_the_arrangement_that_niri_has() {
    let bar = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/bar");
    for backend in PROGRAM_BACKENDS {
        let dir = test_dir("keep", backend);
        let flag = format!("--backend={backend}");
        for package in ["monitors", "included"] {
            fs::create_dir(dir.join(package)).expect("a directory");
            for file in fs::read_dir(bar.join(package)).expect("the package of the example") {
                let file = file.expect("an entry").path();
                fs::copy(&file, dir.join(package).join(file.file_name().expect("a name"))).expect("the file is copied");
            }
        }
        fs::create_dir(dir.join("disk")).expect("the fake disk");
        fs::write(
            dir.join("main.kl"),
            r#"import "kachel/niri"
import "monitors"
import "std/time"

pub fn main()
  monitors.start()
  monitors.set_scale(niri.monitors[0], 2.0)
  print("wanted {monitors.shown[0].width}")
  monitors.confirm()
  time.after(3s, fn() print("shown {monitors.shown[0].width}, {monitors.problem}") end)
end
"#,
        )
        .expect("the program is written");
        let replies = vec![r#"{"Err": "no"}"#.to_string()];
        let mock = Mock::with_replies(&dir.join("s.sock"), initial_state(), vec![dp1_capable()], replies);

        let args = ["run", &flag, "--fake", "time=clock.json", "--fake", "fs=disk", "main.kl"];
        let result = kachel(&dir, &args, Some("s.sock"));
        let requests = change_requests(&mock);
        drop(mock);

        assert!(result.status.success(), "{backend}: the run succeeds: {}", result.stderr);
        assert_eq!(requests.len(), 1, "{backend}: nothing is set back: {requests:?}");
        let expected = "wanted 960\nshown 1920, niri: the change was refused: no\n";
        assert_eq!(result.stdout, expected, "{backend}: the real width is back: {}", result.stderr);
    }
}

/// niri's two keyboard layouts, the first one current: the event that niri sends after the initial state.
const LAYOUTS: &str =
    r#"{"KeyboardLayoutsChanged": {"keyboard_layouts": {"names": ["English (US)", "German"], "current_idx": 0}}}"#;

/// One switch in the first line of the program, before anything else has been read (#354): the callback prints its answer.
const SWITCH_PROGRAM: &str = r#"import "kachel/niri"

fn text(r: Result[(), string]): string
  match r
    Ok(_) => "ok"
    Err(reason) => reason
  end
end

pub fn main()
  niri.switch_keyboard_layout(1, fn(r) print("switch {text(r)}") end)
end
"#;

#[test]
fn the_first_layout_switch_waits_for_the_layouts_that_niri_reports() {
    for backend in PROGRAM_BACKENDS {
        let dir = test_dir("layout-first", backend);
        let flag = format!("--backend={backend}");
        fs::write(dir.join("main.kl"), SWITCH_PROGRAM).expect("the program is written");
        let mut stream = initial_state();
        stream.push(LAYOUTS.to_string());
        let mock = Mock::start(&dir.join("s.sock"), stream);

        let result = kachel(&dir, &["run", &flag, "--fake", "time=clock.json", "main.kl"], Some("s.sock"));
        let requests = mock.requests();
        drop(mock);

        assert!(result.status.success(), "{backend}: the run succeeds: {}", result.stderr);
        assert_eq!(result.stdout, "switch ok\n", "{backend}: the first switch is sent once niri has its layouts");
        let sent = requests.iter().any(|line| {
            matches!(
                serde_json::from_str::<Request>(line),
                Ok(Request::Action(Action::SwitchLayout { layout: LayoutSwitchTarget::Index(1) }))
            )
        });
        assert!(sent, "{backend}: niri receives the switch to layout 1: {requests:?}");
    }
}

#[test]
fn a_layout_switch_without_a_socket_gets_its_error_at_once() {
    for backend in PROGRAM_BACKENDS {
        let dir = test_dir("layout-nosocket", backend);
        let flag = format!("--backend={backend}");
        fs::write(dir.join("main.kl"), SWITCH_PROGRAM).expect("the program is written");

        let result = kachel(&dir, &["run", &flag, "--fake", "time=clock.json", "main.kl"], None);

        assert_eq!(result.status.code(), Some(0), "{backend}: the run ends with 0: {}", result.stderr);
        assert_eq!(result.stdout, "switch niri has no keyboard layouts\n", "{backend}: the callback runs once");
    }
}

#[test]
fn a_layout_switch_whose_connection_ends_before_the_layouts_gets_one_error() {
    for backend in PROGRAM_BACKENDS {
        let dir = test_dir("layout-lost", backend);
        let flag = format!("--backend={backend}");
        fs::write(dir.join("main.kl"), SWITCH_PROGRAM).expect("the program is written");
        // The mock ends the stream after the initial state, so niri never reports its layouts.
        let mock = Mock::start(&dir.join("s.sock"), initial_state());

        let result = kachel(&dir, &["run", &flag, "--fake", "time=clock.json", "main.kl"], Some("s.sock"));
        drop(mock);

        assert!(result.status.success(), "{backend}: the run succeeds: {}", result.stderr);
        assert_eq!(
            result.stdout, "switch the connection to niri ended before it reported its keyboard layouts\n",
            "{backend}: the callback runs exactly once, with the error"
        );
    }
}
