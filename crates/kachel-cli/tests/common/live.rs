//! A headless shell that a test holds on its inspector socket (ADR 0110, #277): the requests of the socket, the change that
//! the test asks for at a moment of its own (`KACHEL_CHANGE_AT=ask`, `backend.change`), the state of the change, and the
//! lines the shell printed (kept in `out.txt` of its directory).

use super::NO_BUS;
use serde_json::{json, Value as Json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

/// The clock of a run: five seconds of fake time, so the timer below fires fifty times.
#[allow(dead_code)]
pub const CLOCK: &str = r#"{"start": "2026-12-19T10:00:00Z", "until": "2026-12-19T10:00:05Z"}"#;

/// A headless shell on the inspector socket, killed on drop. `change` is the value of `KACHEL_CHANGE_AT`, or None when
/// it is unset. Its stdout is kept in `out.txt` of the directory, its stderr in `shell.err`.
#[allow(dead_code)]
pub struct Live {
    child: Child,
    pub socket: PathBuf,
    pub dir: PathBuf,
}

#[allow(dead_code)]
impl Live {
    /// A shell on a fake clock, with no bus (`--fake time=clock.json`). The directory gets `main.kl` and `clock.json`.
    pub fn start(dir: &Path, program: &str, change: Option<&str>) -> Live {
        Live::start_with(dir, program, change, &[])
    }

    /// As `start`, but with the arguments `run_args` after `run --headless` instead of the clock alone (the fakes of a run,
    /// such as `--fake http=http.json`). The directory gets `main.kl`; the files of the fakes are the caller's.
    #[allow(dead_code)]
    pub fn start_with_args(dir: &Path, program: &str, change: Option<&str>, run_args: &[&str]) -> Live {
        fs::write(dir.join("main.kl"), program).expect("the program is written");
        Live::spawn(dir, change, run_args, &[], ".")
    }

    /// As `start`, with the environment entries `env` (a test fault of the JIT, for example).
    pub fn start_with(dir: &Path, program: &str, change: Option<&str>, env: &[(&str, &str)]) -> Live {
        fs::write(dir.join("main.kl"), program).expect("the program is written");
        fs::write(dir.join("clock.json"), CLOCK).expect("the clock is written");
        Live::spawn(dir, change, &["--fake", "time=clock.json"], env, ".")
    }

    /// The sample bar (`examples/bar`) with the fakes of the golden case `fixture` (`tests/golden/inspect/<fixture>`): its
    /// `clock.json`, `niri.json` and `dbus.json` by absolute path, so no copy of the bar is needed. It is run with the
    /// `KACHEL_CHANGE_AT` of `change` (`ask` for the tests of the change). The directory gets only the socket and the output.
    #[allow(dead_code)]
    pub fn start_sample_bar(dir: &Path, fixture: &str, change: Option<&str>) -> Live {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let case = root.join("tests/golden/inspect").join(fixture);
        let fake = |service: &str, file: &str| format!("{service}={}", case.join(file).display());
        let bar = root.join("examples/bar");
        let args = [
            "--fake".to_string(),
            fake("time", "clock.json"),
            "--fake".to_string(),
            fake("niri", "niri.json"),
            "--fake".to_string(),
            fake("dbus", "dbus.json"),
        ];
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        Live::spawn(dir, change, &args, &[], &bar.display().to_string())
    }

    /// A shell on the real session bus at `bus`, with no fake clock: `run --real dbus`, so that its names and calls reach
    /// the bus of the test. The directory gets `main.kl` only.
    pub fn start_on_bus(dir: &Path, program: &str, change: Option<&str>, bus: &str) -> Live {
        fs::write(dir.join("main.kl"), program).expect("the program is written");
        Live::spawn(
            dir,
            change,
            &["--real", "dbus"],
            &[("DBUS_SESSION_BUS_ADDRESS", bus), ("DBUS_SYSTEM_BUS_ADDRESS", NO_BUS)],
            ".",
        )
    }

    /// As `start_on_bus`, with the system bus at `system` too: a program that names `dbus.System` reaches that bus (#298).
    pub fn start_on_buses(dir: &Path, program: &str, change: Option<&str>, session: &str, system: &str) -> Live {
        fs::write(dir.join("main.kl"), program).expect("the program is written");
        Live::spawn(
            dir,
            change,
            &["--real", "dbus"],
            &[("DBUS_SESSION_BUS_ADDRESS", session), ("DBUS_SYSTEM_BUS_ADDRESS", system)],
            ".",
        )
    }

    /// As `start_on_buses_fake_clock`, with the environment entries `env` as well (a stand-in helper, for example).
    #[allow(dead_code)]
    pub fn start_on_buses_fake_clock_env(
        dir: &Path,
        program: &str,
        session: &str,
        system: &str,
        env: &[(&str, &str)],
    ) -> Live {
        fs::write(dir.join("main.kl"), program).expect("the program is written");
        fs::write(dir.join("clock.json"), CLOCK).expect("the clock is written");
        let mut all = vec![("DBUS_SESSION_BUS_ADDRESS", session), ("DBUS_SYSTEM_BUS_ADDRESS", system)];
        all.extend_from_slice(env);
        Live::spawn(dir, None, &["--real", "dbus", "--fake", "time=clock.json"], &all, ".")
    }

    /// As `start_on_buses`, on a fake clock (`--fake time=clock.json`): the test advances the timers and the debounce of a
    /// reload itself. The buses are the ones of the test (`session`, `system`), as in `start_on_buses`.
    #[allow(dead_code)]
    pub fn start_on_buses_fake_clock(dir: &Path, program: &str, session: &str, system: &str) -> Live {
        fs::write(dir.join("main.kl"), program).expect("the program is written");
        fs::write(dir.join("clock.json"), CLOCK).expect("the clock is written");
        Live::spawn(
            dir,
            None,
            &["--real", "dbus", "--fake", "time=clock.json"],
            &[("DBUS_SESSION_BUS_ADDRESS", session), ("DBUS_SYSTEM_BUS_ADDRESS", system)],
            ".",
        )
    }

    fn spawn(dir: &Path, change: Option<&str>, run_args: &[&str], env: &[(&str, &str)], program: &str) -> Live {
        let socket = dir.join("s.sock");
        let mut command = super::kachel();
        command.current_dir(dir).env_remove("KACHEL_CHANGE_AT").env("KACHEL_CHANGE_LOG", "1");
        if let Some(change) = change {
            command.env("KACHEL_CHANGE_AT", change);
        }
        command.envs(env.iter().copied());
        let child = command
            .args(["run", "--headless"])
            .args(run_args)
            .arg("--inspect-socket")
            .arg(&socket)
            .arg(program)
            .stdout(fs::File::create(dir.join("out.txt")).expect("the stdout file"))
            .stderr(fs::File::create(dir.join("shell.err")).expect("the stderr file"))
            .spawn()
            .expect("the shell starts");
        let mut live = Live { child, socket, dir: dir.to_path_buf() };
        let deadline = Instant::now() + Duration::from_secs(30);
        while rpc(&live.socket, "tree", json!({})).is_err() {
            if let Ok(Some(status)) = live.child.try_wait() {
                panic!("the shell exited before it answered ({status})");
            }
            assert!(Instant::now() < deadline, "the shell did not answer within 30 s");
            std::thread::sleep(Duration::from_millis(20));
        }
        live.dir = dir.to_path_buf();
        live
    }

    /// The result of a request, retried for up to 20 s while the socket does not answer.
    pub fn call(&self, method: &str, params: Json) -> Json {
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

    /// Writes `program` in place, then waits for the reload and advances the clock past its debounce (as the hot reload
    /// tests do). Returns the status of the reload.
    pub fn reload_after(&self, program: &str) -> Json {
        let before = self.call("reload.status", json!({}))["generation"].as_u64().expect("a generation");
        fs::write(self.dir.join("main.kl"), program).expect("the edit is written");
        self.wait_for(|| self.call("reload.status", json!({}))["pending"] == true, "the edit is seen");
        self.call("clock.advance", json!({"by": 100}));
        self.wait_for(
            || self.call("reload.status", json!({}))["generation"].as_u64() != Some(before),
            "the reload runs",
        );
        self.call("reload.status", json!({}))
    }

    pub fn wait_for(&self, condition: impl Fn() -> bool, what: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !condition() {
            assert!(Instant::now() < deadline, "{what} within 10 s");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The texts of the `Text` nodes of the surfaces, in order.
    pub fn texts(&self) -> Vec<String> {
        let tree = self.call("tree", json!({}));
        let mut texts = Vec::new();
        for scene in tree["surfaces"].as_object().into_iter().flat_map(|s| s.values()) {
            collect_texts(&scene["root"], &mut texts);
        }
        texts
    }

    pub fn state(&self, path: &str, name: &str) -> Json {
        self.call("state.get", json!({"path": path}))["state"][name].clone()
    }

    pub fn stderr(&self) -> String {
        fs::read_to_string(self.dir.join("shell.err")).unwrap_or_default()
    }

    /// The lines the shell has printed so far, in order.
    pub fn lines(&self) -> Vec<String> {
        fs::read_to_string(self.dir.join("out.txt")).unwrap_or_default().lines().map(str::to_string).collect()
    }

    /// The `change` of the `backend` answer: the state of the change to compiled code of the shell.
    pub fn change(&self) -> String {
        self.call("backend", json!({}))["change"].as_str().expect("the change is a text").to_string()
    }

    /// Asks for the change now (`KACHEL_CHANGE_AT=ask`), and waits until it is `done` or the shell has refused it.
    pub fn change_now(&self) {
        self.call("backend.change", json!({}));
        self.wait_for(|| self.change() == "done", "the shell changed to compiled code");
    }

    /// A click on the node `id` of the bar, as the inspector sends it (`click`).
    pub fn click(&self, id: &str) {
        self.call("click", json!({"surface": "bar-HEADLESS-1", "node": format!("#{id}")}));
    }

    /// A pointer step on the bar at `(x, y)` with `action` (`move`, `down` or `up`), as the inspector sends it (`pointer`).
    pub fn pointer(&self, x: i64, y: i64, action: &str) {
        self.call("pointer", json!({"surface": "bar-HEADLESS-1", "x": x, "y": y, "action": action}));
    }

    /// The names of the open surfaces that start with `prefix`, in the order of the tree.
    pub fn surfaces_named(&self, prefix: &str) -> Vec<String> {
        let tree = self.call("tree", json!({}));
        let surfaces = tree["surfaces"].as_object().expect("the surfaces are an object");
        surfaces.keys().filter(|name| name.starts_with(prefix)).cloned().collect()
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[allow(dead_code)]
fn collect_texts(node: &Json, out: &mut Vec<String>) {
    if let Some(text) = node.pointer("/props/text").and_then(Json::as_str) {
        out.push(text.to_string());
    }
    for child in node["children"].as_array().into_iter().flatten() {
        collect_texts(child, out);
    }
}

/// One request on the socket: the response, or the reason the socket did not answer.
#[allow(dead_code)]
pub fn rpc(socket: &Path, method: &str, params: Json) -> Result<Json, String> {
    let mut stream = UnixStream::connect(socket).map_err(|e| e.to_string())?;
    stream.set_read_timeout(Some(Duration::from_secs(10))).map_err(|e| e.to_string())?;
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
    writeln!(stream, "{request}").map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line).map_err(|e| e.to_string())?;
    serde_json::from_str(&line).map_err(|e| e.to_string())
}
