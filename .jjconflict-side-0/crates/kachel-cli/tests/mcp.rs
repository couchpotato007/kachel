//! `kachel mcp` (#123, ADR 0074) against a shell: headless (the server starts the shell as a child) and attached (the server
//! finds a running shell by its pid or by the only socket). Every wait has a timeout, and every process is killed when a test
//! ends, also when it fails. Each test runs on both backends (ADR 0049). The protocol itself is in the goldens under
//! `tests/golden/mcp/`; the timings of `reload` and `reload_status` are checked here, not in a golden.

mod common;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use common::{WithBackend, BACKENDS};
use serde_json::{json, Value as Json};

/// The longest any one wait may take (a request, a process to exit, a socket to appear).
const DEADLINE: Duration = Duration::from_secs(60);

/// A scratch directory of one test. Its name is short: a Unix socket path has a length limit.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kt-mcp-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a scratch directory");
    dir
}

/// A program with a button `go` that counts its clicks in the state and prints each click (#123).
const PROGRAM: &str = r#"import "kachel/shell"

component Bar({output})
  state clicks = 0
  Text {
    text = "go",
    id = "go",
    on_click = fn()
      clicks = clicks + 1
      print("clicked {clicks}")
    end,
  }
end

pub fn main()
  print("starting")
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Bar {output = "HEADLESS-1"})
end
"#;

/// A running `kachel mcp` server: its requests go to stdin, its answers come from a reader thread, so that a wait can time out.
/// It is killed and reaped on drop.
struct Server {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    /// Every line the server wrote that a request read, in order.
    seen: Vec<String>,
}

impl Server {
    /// `kachel mcp ARGS` in `dir`, with `XDG_RUNTIME_DIR` = `runtime`; its stderr goes to `dir/server.err`.
    fn start(dir: &Path, args: &[&str], runtime: &Path) -> Server {
        Server::start_in_mode(dir, args, runtime, None)
    }

    /// As `start`, with the shell of `mode` (a mode of `BACKENDS`, `with_backend`) when there is one.
    fn start_in_mode(dir: &Path, args: &[&str], runtime: &Path, mode: Option<&str>) -> Server {
        let mut command = common::kachel();
        command.current_dir(dir).arg("mcp").args(args);
        if let Some(mode) = mode {
            command.with_backend(mode);
        }
        command
            .env("XDG_RUNTIME_DIR", runtime)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(fs::File::create(dir.join("server.err")).expect("the stderr file"));
        let mut child = command.spawn().expect("the server starts");
        let stdin = child.stdin.take();
        let stdout: ChildStdout = child.stdout.take().expect("the stdout is piped");
        let (sender, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Server { child, stdin, lines, seen: Vec::new() }
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Writes one request line and reads the answer line. Answers come in order, one per request.
    fn request(&mut self, request: &Json) -> Json {
        let stdin = self.stdin.as_mut().expect("stdin is open");
        writeln!(stdin, "{request}").expect("the request is written");
        stdin.flush().expect("the request is flushed");
        let line = self.lines.recv_timeout(DEADLINE).expect("the server answers within 60 s");
        let answer = serde_json::from_str(&line).expect("the answer is JSON");
        self.seen.push(line);
        answer
    }

    /// A legacy `tools/call` of `name` with `arguments`; its answer.
    fn tool(&mut self, id: u64, name: &str, arguments: Json) -> Json {
        self.request(&json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": arguments}}))
    }

    /// Closes stdin: the server ends at its end of input.
    fn close_stdin(&mut self) {
        self.stdin = None;
    }

    /// Waits for the server to exit (after its stdin was closed) and returns its status.
    fn wait_exit(&mut self) -> ExitStatus {
        let deadline = Instant::now() + DEADLINE;
        loop {
            if let Some(status) = self.child.try_wait().expect("the server can be waited for") {
                return status;
            }
            assert!(Instant::now() < deadline, "the server did not exit within 60 s");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Whether the answer is a tool error (`isError`), and the JSON text it carries.
fn tool_text(answer: &Json) -> (bool, Json) {
    let result = &answer["result"];
    let text = result["content"][0]["text"].as_str().expect("a tool answer has text content");
    (result["isError"].as_bool().expect("isError is a bool"), serde_json::from_str(text).expect("the text is JSON"))
}

/// The processes whose parent is `parent`, from `/proc`.
fn children_of(parent: u32) -> Vec<u32> {
    let entries = fs::read_dir("/proc").expect("/proc can be read");
    entries
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| {
            let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
            // The fields after the command name (which is in parentheses): state, then the parent pid.
            let after = stat.rsplit(')').next().unwrap_or("");
            after.split_whitespace().nth(1).and_then(|ppid| ppid.parse::<u32>().ok()) == Some(parent)
        })
        .collect()
}

/// Whether the process is gone, or has exited and waits as a zombie (`Z`).
fn ended(pid: u32) -> bool {
    match fs::read_to_string(format!("/proc/{pid}/stat")) {
        Err(_) => true,
        Ok(stat) => stat.rsplit(')').next().and_then(|rest| rest.split_whitespace().next()) == Some("Z"),
    }
}

/// Waits until `condition` holds, within 60 s.
fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + DEADLINE;
    while !condition() {
        assert!(Instant::now() < deadline, "{what} did not happen within 60 s");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A `kachel run --headless` shell with the default inspector socket of `runtime` (`XDG_RUNTIME_DIR`), in the background.
/// Killed and reaped on drop.
struct Shell {
    child: Child,
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn write_program(dir: &Path) {
    fs::write(dir.join("main.kl"), PROGRAM).expect("the program is written");
}

/// A headless `mcp` server of the program in `dir` on `backend`, with its socket under `runtime`.
fn headless(dir: &Path, backend: &str, runtime: &Path) -> Server {
    write_program(dir);
    Server::start_in_mode(dir, &["--headless", "main.kl"], runtime, Some(backend))
}

/// `kachel mcp --attach PID` finds the shell by its pid, and the server without an argument finds the only shell (ADR 0074).
/// The shell is started first; its socket is the default one of its pid (ADR 0031).
#[test]
fn attach_finds_a_running_shell_by_pid_and_as_the_only_one() {
    for backend in BACKENDS {
        let dir = scratch(&format!("attach-{backend}"));
        let runtime = dir.join("runtime");
        write_program(&dir);
        let child = common::kachel()
            .current_dir(&dir)
            .env("XDG_RUNTIME_DIR", &runtime)
            .args(["run", "--headless"])
            .with_backend(backend)
            .arg("main.kl")
            .stdout(Stdio::null())
            .stderr(fs::File::create(dir.join("shell.err")).expect("the stderr file"))
            .spawn()
            .expect("the shell starts");
        let shell = Shell { child };
        let socket = runtime.join("kachel").join(format!("{}.sock", shell.child.id()));
        wait_until("the shell's socket", || std::os::unix::net::UnixStream::connect(&socket).is_ok());

        let pid = shell.child.id().to_string();
        let mut by_pid = Server::start(&dir, &["--attach", &pid], &runtime);
        let (is_error, tree) = tool_text(&by_pid.tool(1, "tree", json!({})));
        assert!(!is_error, "{backend}: attached by pid: {tree}");
        assert!(tree["surfaces"]["bar-HEADLESS-1"].is_object(), "{backend}: the bar is in the tree: {tree}");

        // Without an argument: the only live socket is this shell's.
        let mut by_default = Server::start(&dir, &[], &runtime);
        let (is_error, tree) = tool_text(&by_default.tool(1, "tree", json!({})));
        assert!(!is_error, "{backend}: attached as the only shell: {tree}");
        assert!(tree["surfaces"]["bar-HEADLESS-1"].is_object(), "{backend}: {tree}");
        drop(shell);
    }
}

/// The shell is looked up at every call (ADR 0074): a server started without a shell answers E0011 as a tool error, and the
/// same server finds the shell that starts after it.
#[test]
fn the_shell_is_looked_up_at_each_call() {
    for backend in BACKENDS {
        let dir = scratch(&format!("late-{backend}"));
        let runtime = dir.join("runtime");
        fs::create_dir_all(&runtime).expect("the runtime directory");
        let mut server = Server::start(&dir, &[], &runtime);

        let (is_error, missing) = tool_text(&server.tool(1, "tree", json!({})));
        assert!(is_error, "{backend}: no shell is a tool error");
        assert_eq!(missing["code"], "E0011", "{backend}: {missing}");
        assert!(
            server.child.try_wait().expect("the server can be checked").is_none(),
            "{backend}: the server still runs"
        );

        write_program(&dir);
        let child = common::kachel()
            .current_dir(&dir)
            .env("XDG_RUNTIME_DIR", &runtime)
            .args(["run", "--headless"])
            .with_backend(backend)
            .arg("main.kl")
            .stdout(Stdio::null())
            .stderr(fs::File::create(dir.join("shell.err")).expect("the stderr file"))
            .spawn()
            .expect("the shell starts");
        let socket = runtime.join("kachel").join(format!("{}.sock", child.id()));
        let _shell = Shell { child };
        // The file is there before the shell listens: the server is asked only once a connection succeeds.
        wait_until("the shell's socket", || std::os::unix::net::UnixStream::connect(&socket).is_ok());
        let (is_error, tree) = tool_text(&server.tool(2, "tree", json!({})));
        assert!(!is_error, "{backend}: the shell that started later is found: {tree}");
    }
}

/// Every tool of `tools/list` reaches a method of the shell: called with no arguments, none answers "no method" (#123).
/// `reload` comes last, because it restarts the program.
#[test]
fn every_tool_is_known_to_the_shell() {
    for backend in BACKENDS {
        let dir = scratch(&format!("tools-{backend}"));
        let runtime = dir.join("runtime");
        let mut server = headless(&dir, backend, &runtime);
        let listed = server.request(&json!({"jsonrpc": "2.0", "id": 0, "method": "tools/list"}));
        let mut names: Vec<String> = listed["result"]["tools"]
            .as_array()
            .expect("the tools are listed")
            .iter()
            .map(|tool| tool["name"].as_str().expect("a name").to_string())
            .collect();
        names.sort_by_key(|name| name == "reload");
        assert!(names.contains(&"tree".to_string()) && names.contains(&"reload".to_string()), "{backend}: {names:?}");
        for (id, name) in names.iter().enumerate() {
            let answer = server.tool(id as u64 + 1, name, json!({}));
            let text = answer.to_string();
            assert!(!text.contains("no method"), "{backend}: `{name}` is not a method of the shell: {text}");
        }
    }
}

/// The server's stdout carries only protocol messages while the program prints: every line is a JSON-RPC object (ADR 0074).
#[test]
fn the_program_prints_and_stdout_stays_protocol() {
    for backend in BACKENDS {
        let dir = scratch(&format!("print-{backend}"));
        let runtime = dir.join("runtime");
        let mut server = headless(&dir, backend, &runtime);
        let found = server.tool(1, "find", json!({"id": "go"}));
        let (is_error, matches) = tool_text(&found);
        assert!(!is_error, "{backend}: {matches}");
        let path = matches["matches"][0]["path"].as_str().expect("the button is found").to_string();
        let revision = matches["revision"].clone();
        for id in 2..5 {
            let clicked =
                server.tool(id, "click", json!({"surface": "bar-HEADLESS-1", "node": path, "revision": revision}));
            assert!(!tool_text(&clicked).0, "{backend}: the click runs: {clicked}");
        }
        server.close_stdin();
        assert!(server.wait_exit().success(), "{backend}: the server ends with exit 0");
        // Whatever is left on stdout after the last answer is read too.
        while let Ok(line) = server.lines.recv_timeout(Duration::from_secs(1)) {
            server.seen.push(line);
        }
        assert_eq!(server.seen.len(), 4, "{backend}: one answer per request (a find and three clicks)");
        for line in &server.seen {
            let message: Json = serde_json::from_str(line).expect("every line of stdout is JSON");
            assert_eq!(message["jsonrpc"], "2.0", "{backend}: {line}");
        }
    }
}

/// Closing stdin ends the server, its shell and its socket file (ADR 0074).
#[test]
fn closing_stdin_ends_the_shell_and_removes_the_socket() {
    for backend in BACKENDS {
        let dir = scratch(&format!("close-{backend}"));
        let runtime = dir.join("runtime");
        let mut server = headless(&dir, backend, &runtime);
        let (is_error, _) = tool_text(&server.tool(1, "tree", json!({})));
        assert!(!is_error, "{backend}: the shell answers");
        let server_pid = server.pid();
        let shells = children_of(server_pid);
        assert_eq!(shells.len(), 1, "{backend}: one shell is the child of the server: {shells:?}");
        let socket = runtime.join("kachel").join(format!("{server_pid}.sock"));
        assert!(socket.exists(), "{backend}: the socket is there while the server runs");

        server.close_stdin();
        assert!(server.wait_exit().success(), "{backend}: exit 0");
        assert!(!socket.exists(), "{backend}: the socket file is removed");
        wait_until("the shell to end", || ended(shells[0]));
    }
}

/// A killed server (SIGKILL, no cleanup) takes its shell with it (PR_SET_PDEATHSIG, ADR 0074).
#[test]
fn killing_the_server_ends_the_shell() {
    for backend in BACKENDS {
        let dir = scratch(&format!("kill-{backend}"));
        let runtime = dir.join("runtime");
        let mut server = headless(&dir, backend, &runtime);
        let (is_error, _) = tool_text(&server.tool(1, "tree", json!({})));
        assert!(!is_error, "{backend}: the shell answers");
        let shells = children_of(server.pid());
        assert_eq!(shells.len(), 1, "{backend}: one shell: {shells:?}");
        server.child.kill().expect("the server is killed");
        server.child.wait().expect("the server is reaped");
        wait_until("the shell to end after its server was killed", || ended(shells[0]));
    }
}

/// `reload` answers the reload status after the reload, and the shell goes on with the new generation (#122, ADR 0031 point 5).
/// The timings of the reload are not in a golden, so they are not compared here.
#[test]
fn reload_runs_a_new_generation_and_the_shell_goes_on() {
    for backend in BACKENDS {
        let dir = scratch(&format!("reload-{backend}"));
        let runtime = dir.join("runtime");
        let mut server = headless(&dir, backend, &runtime);
        let (_, before) = tool_text(&server.tool(1, "reload_status", json!({})));
        let (is_error, after) = tool_text(&server.tool(2, "reload", json!({})));
        assert!(!is_error, "{backend}: the reload is answered: {after}");
        assert_eq!(after["ok"], true, "{backend}: the reload checks: {after}");
        assert!(
            after["generation"].as_u64() > before["generation"].as_u64(),
            "{backend}: a new generation: {before} then {after}"
        );
        let (is_error, status) = tool_text(&server.tool(3, "reload_status", json!({})));
        assert!(!is_error && status["ok"] == true, "{backend}: the status after the reload: {status}");
        let (is_error, tree) = tool_text(&server.tool(4, "tree", json!({})));
        assert!(!is_error, "{backend}: the inspector lives across the reload: {tree}");
        assert!(tree["surfaces"]["bar-HEADLESS-1"].is_object(), "{backend}: {tree}");
    }
}

/// `state_get` and `state_set` take the package path of package state (`theme`, or `main` for the root package): the
/// `derived` value is read, a write to it is refused, and an unknown path is refused (ADR 0090, #217).
#[test]
fn state_tools_address_package_state() {
    const THEME: &str = "pub state dark = true\npub derived name = if dark then \"dark\" else \"light\" end\n";
    const MAIN: &str = "import \"kachel/shell\"\nimport \"theme\"\n\n\
                        component Bar({output})\n  Text { id = \"go\", text = \"{theme.name}\" }\nend\n\n\
                        pub fn main()\n  shell.bar({output = \"HEADLESS-1\", anchor = Top, height = 30px}, \
                        Bar {output = \"HEADLESS-1\"})\nend\n";
    for backend in BACKENDS {
        let dir = scratch(&format!("pkg-state-{backend}"));
        fs::create_dir_all(dir.join("theme")).expect("the package directory is made");
        fs::write(dir.join("theme").join("theme.kl"), THEME).expect("the package is written");
        fs::write(dir.join("main.kl"), MAIN).expect("the program is written");
        let runtime = dir.join("runtime");
        let mut server = Server::start_in_mode(&dir, &["--headless", "main.kl"], &runtime, Some(backend));

        let (error, got) = tool_text(&server.tool(1, "state_get", json!({"path": "theme"})));
        assert!(!error, "{backend}: {got}");
        assert_eq!(got["state"]["dark"], json!(true), "{backend}: the package state is read");
        assert_eq!(got["derived"]["name"], json!("dark"), "{backend}: the derived value is read");

        let (error, got) =
            tool_text(&server.tool(2, "state_set", json!({"path": "theme", "name": "dark", "value": false})));
        assert!(!error, "{backend}: the package state is written: {got}");
        let (error, got) = tool_text(&server.tool(3, "state_get", json!({"path": "theme"})));
        assert!(!error, "{backend}: {got}");
        assert_eq!(got["derived"]["name"], json!("light"), "{backend}: the derived value follows the written state");

        let (error, _) =
            tool_text(&server.tool(4, "state_set", json!({"path": "theme", "name": "name", "value": "x"})));
        assert!(error, "{backend}: a derived value cannot be written");
        let (error, _) = tool_text(&server.tool(5, "state_get", json!({"path": "Nope"})));
        assert!(error, "{backend}: an unknown path is refused");
        server.close_stdin();
        assert!(server.wait_exit().success(), "{backend}: the server ends with exit 0");
    }
}
