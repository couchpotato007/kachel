//! The private bus of the tests (ADR 0102, point 7): a `dbus-daemon` of a test, in a directory of its own, with the
//! helpers that wait for it and run `kachel` beside it. The D-Bus tests (`dbus.rs`) and the notification tests share
//! them.
#![allow(dead_code)]

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use super::WithBackend;

/// The directories of the buses of this process: each test has one of its own.
static NEXT_BUS: AtomicUsize = AtomicUsize::new(0);

/// A `dbus-daemon` of the test, with its own configuration and socket. The daemon ends with the guard; `stop` ends it
/// before that (a bus that ends).
pub struct PrivateBus {
    pub dir: PathBuf,
    pub address: String,
    daemon: Option<Child>,
}

impl PrivateBus {
    pub fn start() -> PrivateBus {
        let n = NEXT_BUS.fetch_add(1, Ordering::Relaxed);
        // The socket's path is short: a path longer than 108 bytes is no socket.
        let dir = std::env::temp_dir().join(format!("kd-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("the directory is made");
        let socket = dir.join("bus");
        let address = format!("unix:path={}", socket.display());
        let config = dir.join("bus.conf");
        // The services that the bus may start are the files of `services` (none, unless a test writes one).
        let services = dir.join("services");
        fs::create_dir_all(&services).expect("the services directory is made");
        let text = format!(
            "<!DOCTYPE busconfig PUBLIC \"-//freedesktop//DTD D-BUS Bus Configuration 1.0//EN\"\n \
             \"http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd\">\n<busconfig>\n  <type>session</type>\n  \
             <listen>{address}</listen>\n  <servicedir>{}</servicedir>\n  <auth>EXTERNAL</auth>\n  \
             <policy context=\"default\">\n    \
             <allow send_destination=\"*\" eavesdrop=\"true\"/>\n    <allow eavesdrop=\"true\"/>\n    \
             <allow own=\"*\"/>\n  </policy>\n</busconfig>\n",
            services.display()
        );
        fs::write(&config, text).expect("the configuration is written");
        let daemon = spawn_daemon(&config);
        let bus = PrivateBus { dir, address, daemon: Some(daemon) };
        // The file of the socket exists before the daemon listens on it: the bus is up when a connection is accepted.
        wait_until(|| std::os::unix::net::UnixStream::connect(&socket).is_ok(), "the private bus listens");
        bus
    }

    /// Starts the daemon again on the configuration of the test, so at the address it had: a bus that is back after `stop`.
    pub fn restart(&mut self) {
        self.stop();
        let socket = self.dir.join("bus");
        let _ = fs::remove_file(&socket);
        self.daemon = Some(spawn_daemon(&self.dir.join("bus.conf")));
        wait_until(|| std::os::unix::net::UnixStream::connect(&socket).is_ok(), "the private bus listens again");
    }

    /// Ends the daemon: the connections of the bus end, and the bus is not there any more.
    pub fn stop(&mut self) {
        if let Some(mut daemon) = self.daemon.take() {
            let _ = daemon.kill();
            let _ = daemon.wait();
        }
    }
}

impl Drop for PrivateBus {
    fn drop(&mut self) {
        self.stop();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Starts the `dbus-daemon` of the devshell on the configuration `config`, with no session or system bus of its own.
fn spawn_daemon(config: &Path) -> Child {
    Command::new("dbus-daemon")
        .arg("--nofork")
        .arg(format!("--config-file={}", config.display()))
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .env("DBUS_SYSTEM_BUS_ADDRESS", super::NO_BUS)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("dbus-daemon of the devshell starts")
}

/// Waits until `condition` holds, for at most 10 s on the real clock (other suites may run beside this one). Panics with `what` when the time is up.
pub fn wait_until(condition: impl Fn() -> bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(Instant::now() < deadline, "{what} did not happen within 10 s");
        thread::sleep(Duration::from_millis(10));
    }
}

/// A `kachel` that a test started. It ends with the test, also when an assertion of the test fails.
pub struct Running(pub Child);

impl std::ops::Deref for Running {
    type Target = Child;

    fn deref(&self) -> &Child {
        &self.0
    }
}

impl std::ops::DerefMut for Running {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.0
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Starts `kachel run` with `args` on the program of `dir` with the stdout piped, and sends its lines to the returned
/// channel as they come.
pub fn run_streaming(dir: &Path, bus: &str, args: &[&str]) -> (Running, mpsc::Receiver<String>) {
    run_streaming_on(dir, bus, super::NO_BUS, args)
}

/// As `run_streaming`, with the system bus at `system` too: a program that names `dbus.System` reaches that bus.
pub fn run_streaming_on(dir: &Path, bus: &str, system: &str, args: &[&str]) -> (Running, mpsc::Receiver<String>) {
    spawn_streaming(dir, bus, system, None, args)
}

/// As `run_streaming_on`, in the mode `mode` of `BACKENDS` (`with_backend`): the flag, or for `change` the variable that
/// changes the shell at turn 2.
pub fn run_streaming_mode(
    dir: &Path,
    bus: &str,
    system: &str,
    mode: &str,
    args: &[&str],
) -> (Running, mpsc::Receiver<String>) {
    spawn_streaming(dir, bus, system, Some(mode), args)
}

fn spawn_streaming(
    dir: &Path,
    bus: &str,
    system: &str,
    mode: Option<&str>,
    args: &[&str],
) -> (Running, mpsc::Receiver<String>) {
    let errors = fs::File::create(dir.join("stderr.txt")).expect("the stderr file is made");
    let mut command = super::kachel();
    command.args(["run", "--real", "dbus"]);
    if let Some(mode) = mode {
        command.with_backend(mode);
    }
    let mut child = command
        .args(args)
        .arg("main.kl")
        .env("DBUS_SESSION_BUS_ADDRESS", bus)
        .env("DBUS_SYSTEM_BUS_ADDRESS", system)
        .current_dir(dir)
        .stdout(Stdio::piped())
        .stderr(errors)
        .spawn()
        .expect("kachel runs");
    let stdout = child.stdout.take().expect("the stdout is piped");
    let (lines_tx, lines) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if lines_tx.send(line).is_err() {
                return;
            }
        }
    });
    (Running(child), lines)
}

/// The line that starts with `prefix`, from `lines`, for at most 2 s on the real clock.
pub fn line_starting(lines: &mpsc::Receiver<String>, prefix: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut seen = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let Ok(line) = lines.recv_timeout(left) else {
            panic!("no line `{prefix}` within 2 s; the lines were {seen:?}");
        };
        if line.starts_with(prefix) {
            return line;
        }
        seen.push(line);
    }
}
