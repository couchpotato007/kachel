//! The setup of `scripts/nested-niri.sh` for the tests on a nested niri (ADR 0032 amendment, #260): the directory of a
//! test, the tools that are needed, and `NestedNiri`, which starts the setup and ends it when it is dropped. Shared by
//! `nested_niri.rs` and `clipboard.rs`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::Value as Json;

/// The one implementation of the setup (`scripts/nested-niri.sh`); the tests start it, as an agent does by hand.
pub const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/nested-niri.sh");

/// The sample bar, which every test copies into the setup's directory.
pub const BAR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/bar");

/// The size of the output of the setup (`scripts/nested-niri.sh`: one output that fills the sway output of 1280 by
/// 800).
pub const OUTPUT_SIZE: (u32, u32) = (1280, 800);

/// The longest the setup may take to be ready: the script's limit of 20 s for each server, and the two servers in turn.
pub const READY: Duration = Duration::from_secs(60);

/// The tests run one at a time.
pub static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Whether every tool of the setup is on PATH; prints the first one that is not (the test is then skipped).
pub fn tools_present() -> bool {
    for tool in ["sway", "grim", "timeout", "niri", "wtype", "setpriv", "dbus-daemon", "dbus-send", "notify-send"] {
        if !on_path(tool) {
            eprintln!("skipped: `{tool}` is not on PATH; the nested niri runs in the devshell (`nix develop`)");
            return false;
        }
    }
    true
}

/// Whether `name` is an executable on PATH.
pub fn on_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(name).is_file()))
}

/// A directory of the test, short enough for the sockets of the setup (a unix socket path has at most 107 bytes).
pub fn test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kn{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

/// Removes the directory of a test and the stderr file of its setup.
pub fn remove_test_dir(dir: &Path) {
    let _ = fs::remove_dir_all(dir);
    let _ = fs::remove_file(dir.with_extension("err"));
}

/// The setup of `scripts/nested-niri.sh` in `dir`, ready (its `env` file is there). Dropping it ends the setup with
/// SIGTERM, and kills it after ten seconds if it has not ended.
pub struct NestedNiri {
    pub child: Child,
    pub dir: PathBuf,
    pub env: Vec<(String, String)>,
}

impl NestedNiri {
    /// The setup in `dir`, which must be new or empty; panics when it does not start.
    pub fn start(dir: &Path) -> NestedNiri {
        NestedNiri::try_start(dir, None).unwrap_or_else(|why| panic!("the setup does not start: {why}"))
    }

    /// The setup in `dir`, with `config` as `NESTED_NIRI_CONFIG` when given. Err with the reason when the script ends
    /// before the setup is ready; its stderr is in the file next to `dir`, named `DIR.err`.
    pub fn try_start(dir: &Path, config: Option<&Path>) -> Result<NestedNiri, String> {
        NestedNiri::try_start_with(dir, config, false)
    }

    /// The setup in `dir` with a private PipeWire and WirePlumber (`scripts/nested-niri.sh --audio`, ADR 0113, #289); panics
    /// when it does not start.
    pub fn start_with_audio(dir: &Path) -> NestedNiri {
        NestedNiri::try_start_with(dir, None, true)
            .unwrap_or_else(|why| panic!("the setup with audio does not start: {why}"))
    }

    /// `try_start`, with the audio of the setup when `audio` is set.
    pub fn try_start_with(dir: &Path, config: Option<&Path>, audio: bool) -> Result<NestedNiri, String> {
        let _ = fs::remove_dir_all(dir);
        fs::create_dir_all(dir).expect("the directory of the setup is created");
        let err = dir.with_extension("err");
        let mut command = Command::new("setpriv");
        command.args(["--pdeathsig", "TERM", SCRIPT]);
        if audio {
            command.arg("--audio");
        }
        command.arg(dir).env_remove("NESTED_NIRI_CONFIG").stdin(Stdio::null());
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
    pub fn var(&self, name: &str) -> &str {
        &self.env.iter().find(|(key, _)| key == name).unwrap_or_else(|| panic!("the setup has no {name}")).1
    }

    /// A command in the setup's environment.
    pub fn command(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        // The setup has no display or sway socket of its own; the ones of the caller are not used (as the script does).
        command.env_remove("DISPLAY").env_remove("SWAYSOCK");
        for (name, value) in &self.env {
            command.env(name, value);
        }
        command
    }

    /// `niri msg -j ARGS`, parsed.
    pub fn niri_json(&self, args: &[&str]) -> Json {
        let out = self.command("niri").args(["msg", "-j"]).args(args).output().expect("niri msg runs");
        assert!(out.status.success(), "niri msg {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).expect("niri msg prints JSON")
    }

    /// `niri msg action ARGS`.
    pub fn niri_action(&self, args: &[&str]) {
        let out = self.command("niri").args(["msg", "action"]).args(args).output().expect("niri msg runs");
        assert!(out.status.success(), "niri msg action {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    }

    /// The directory of the setup's runtime files (`XDG_RUNTIME_DIR`).
    pub fn runtime_dir(&self) -> PathBuf {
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
pub fn parse_env(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| line.strip_prefix("export "))
        .filter_map(|line| {
            let (name, value) = line.split_once('=')?;
            Some((name.to_string(), value.trim_matches('\'').to_string()))
        })
        .collect()
}

/// The last lines of a log, for a message.
pub fn tail(log: &Path) -> String {
    let text = fs::read_to_string(log).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(30)..].join(" | ")
}

/// Copies `input` with `wl-copy` (extra arguments first, such as `--primary` or `-t image/png`).
pub fn wl_copy(setup: &NestedNiri, args: &[&str], input: &[u8]) {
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
pub fn wl_paste(setup: &NestedNiri, args: &[&str]) -> Vec<u8> {
    let out = setup.command("wl-paste").args(args).output().expect("wl-paste runs");
    assert!(out.status.success(), "wl-paste {args:?} ends with {}", out.status);
    out.stdout
}
