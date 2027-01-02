//! The one program a Kachel program starts on the system bus (#329, part B): `nmcli connection import type openvpn`, behind the
//! service `org.kachel.Nmcli`. A call to that service is never sent to a bus: this module answers it. The program starts only
//! in a run on the desktop (see `allow`); with a fake bus or none, no call reaches this module (the fake answers from its file).
//! It starts with `LC_ALL=C` (so that the texts are English), no shell, and no stdin, and it is stopped after `LIMIT`, so
//! that it ends before the call's own limit. Its output is never printed: a problem is its first error line.

use std::ffi::OsStr;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use calloop::channel::Sender;

use super::real::News;
use super::value::Value;
use super::{Outcome, Reply, Request, DISCONNECTED};

/// The service that answers the import, its one method and the names of its errors.
pub const SERVICE: &str = "org.kachel.Nmcli";
const METHOD: &str = "ImportOpenVpn";
pub const NO_PLUGIN: &str = "org.kachel.Nmcli.NoPlugin";
pub const NO_PROGRAM: &str = "org.kachel.Nmcli.NoProgram";
pub const FAILED: &str = "org.kachel.Nmcli.Failed";
const UNKNOWN_METHOD: &str = "org.freedesktop.DBus.Error.UnknownMethod";
const INVALID_ARGS: &str = "org.freedesktop.DBus.Error.InvalidArgs";

/// The time after which nmcli is stopped: shorter than the limit of a call (10 s), so that the answer is a `Failed`.
pub const LIMIT: Duration = Duration::from_secs(9);

const PLUGIN_TEXT: &str = "the OpenVPN plugin of NetworkManager is not installed (networkmanager-openvpn)";
const HEADLESS_TEXT: &str = "a headless run does not start nmcli: the OpenVPN import needs a run with the desktop";

/// Whether this run may start the program. Off until the command line says so: `render`, `test` and a headless run have
/// `--real dbus` too, and none of them may change the machine's connections.
static ALLOWED: AtomicBool = AtomicBool::new(false);

/// Lets this process start nmcli: only for a run on the desktop, with no fake, no snapshot and not headless.
pub fn allow() {
    ALLOWED.store(true, Ordering::Relaxed);
}

/// Whether a call goes to this service (it is then answered here, and not sent to a bus).
pub fn is_ours(request: &Request) -> bool {
    request.service == SERVICE
}

/// Answers a call of the service. The program, if it starts, runs on a thread of its own; its answer is `News::Reply` of
/// the call `id`, as the answers of the buses are. Every other refusal is at once.
pub fn call(id: u64, request: &Request, news: Sender<News>) -> Outcome {
    let path = match checked(request) {
        Ok(path) => path,
        Err(reply) => return Outcome::Now(reply),
    };
    if !ALLOWED.load(Ordering::Relaxed) {
        return Outcome::Now(headless_reply());
    }
    thread::spawn(move || {
        // nmcli talks to the same system bus: without it nothing is started.
        let reply = match super::real::system_bus_reachable() {
            Ok(()) => import(OsStr::new("nmcli"), &path, LIMIT),
            Err(reply) => reply,
        };
        let _ = news.send(News::Reply(id, reply));
    });
    Outcome::Later
}

/// The one method with one string argument (the path), or the refusal that names what is wrong.
fn checked(request: &Request) -> Result<String, Reply> {
    if request.method != METHOD {
        return Err(Reply::error(UNKNOWN_METHOD, &format!("{SERVICE} has the method {METHOD} only")));
    }
    match request.args.as_slice() {
        [Value::Str(path)] => Ok(path.clone()),
        _ => Err(Reply::error(INVALID_ARGS, &format!("{METHOD} takes one string: the path of the file"))),
    }
}

/// The program's import of `path`, started as `program` and stopped after `limit`. The path must be absolute and name a
/// file that exists. The answer is the new connection's UUID, or a problem.
pub fn import(program: &OsStr, path: &str, limit: Duration) -> Reply {
    if !Path::new(path).is_absolute() || !Path::new(path).is_file() {
        return failed("the path must be an absolute path of an existing file");
    }
    let spawned = Command::new(program)
        .args(["--terse", "connection", "import", "type", "openvpn", "file", path])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Reply::error(NO_PROGRAM, "nmcli is not installed")
        }
        Err(e) => return failed(&format!("cannot start nmcli: {e}")),
    };
    let out = read_later(child.stdout.take());
    let err = read_later(child.stderr.take());
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if start.elapsed() < limit => thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let Some(status) = status else {
        return failed("nmcli did not answer in time and was stopped");
    };
    let wait = Duration::from_secs(1);
    let stdout = out.recv_timeout(wait).unwrap_or_default();
    let stderr = err.recv_timeout(wait).unwrap_or_default();
    if status.success() {
        match uuid_of(&stdout) {
            Some(uuid) => Reply {
                name: String::new(),
                message: String::new(),
                values: vec![Value::Str(uuid)],
                descriptors: Vec::new(),
            },
            None => failed("nmcli gave no connection id"),
        }
    } else {
        failure_of(&stderr)
    }
}

/// The text of a stream, read by a thread of its own and sent once it ends (the text is empty when there is no stream).
fn read_later<R: Read + Send + 'static>(stream: Option<R>) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut stream) = stream {
            let _ = stream.read_to_string(&mut text);
        }
        let _ = tx.send(text);
    });
    rx
}

fn failed(message: &str) -> Reply {
    Reply::error(FAILED, message)
}

/// The UUID of nmcli's line `Connection 'x' (UUID) successfully added.`: the text in the last pair of brackets of that line.
pub fn uuid_of(stdout: &str) -> Option<String> {
    let line = stdout.lines().find(|l| l.contains("successfully added"))?;
    let close = line.rfind(')')?;
    let open = line[..close].rfind('(')?;
    let uuid = line[open + 1..close].trim();
    (!uuid.is_empty()).then(|| uuid.to_string())
}

/// The problem of a failed import, from nmcli's error output: a missing VPN plugin has its own name, anything else is the
/// first line with its `Error: ` taken away.
pub fn failure_of(stderr: &str) -> Reply {
    if stderr.contains("failed to find VPN plugin") {
        return Reply::error(NO_PLUGIN, PLUGIN_TEXT);
    }
    let first = stderr.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("nmcli failed");
    failed(first.strip_prefix("Error: ").unwrap_or(first))
}

/// The answer of a call when the run is headless (the refusal of the real bus, tested here).
pub fn headless_reply() -> Reply {
    Reply::error(DISCONNECTED, HEADLESS_TEXT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A scratch directory of the test, with a script of `body` as `nmcli`.
    fn script(name: &str, body: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("kachel-nmcli-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("the directory is made");
        let path = dir.join("nmcli");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("the script is written");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("the script is executable");
        path
    }

    /// A file that exists, as the path of the import.
    fn file() -> String {
        let path = std::env::temp_dir().join(format!("kachel-nmcli-{}.ovpn", std::process::id()));
        std::fs::write(&path, "client\n").expect("the file is written");
        path.to_string_lossy().into_owned()
    }

    fn text_of(reply: &Reply) -> Option<String> {
        match reply.values.first() {
            Some(Value::Str(s)) => Some(s.clone()),
            _ => None,
        }
    }

    #[test]
    fn a_successful_import_gives_the_uuid_of_the_output() {
        let program =
            script("ok", "echo \"Connection 'vpn' (7c1d2e3f-0a1b-4c2d-8e3f-112233445566) successfully added.\"");
        let reply = import(program.as_os_str(), &file(), LIMIT);
        assert_eq!(text_of(&reply).as_deref(), Some("7c1d2e3f-0a1b-4c2d-8e3f-112233445566"), "{reply:?}");
    }

    #[test]
    fn a_missing_plugin_is_its_own_name_and_a_missing_program_is_another() {
        let program = script("plugin", "echo 'Error: failed to find VPN plugin for openvpn.' >&2; exit 10");
        let reply = import(program.as_os_str(), &file(), LIMIT);
        assert_eq!(reply.name, NO_PLUGIN);
        let missing = import(OsStr::new("/nonexistent/kachel-nmcli"), &file(), LIMIT);
        assert_eq!(missing.name, NO_PROGRAM);
    }

    #[test]
    fn a_program_that_is_too_slow_is_stopped_and_fails() {
        let program = script("slow", "exec sleep 30");
        let started = Instant::now();
        let reply = import(program.as_os_str(), &file(), Duration::from_millis(300));
        assert_eq!(reply.name, FAILED);
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the program was stopped at once: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_path_that_is_not_absolute_or_not_a_file_fails_without_a_program() {
        let program = script("never", "touch marker-file; exit 1");
        assert_eq!(import(program.as_os_str(), "relative.ovpn", LIMIT).name, FAILED);
        assert_eq!(import(program.as_os_str(), "/nonexistent/none.ovpn", LIMIT).name, FAILED);
    }

    #[test]
    fn the_output_gives_the_uuid_and_the_errors_give_their_first_line() {
        assert_eq!(uuid_of("Connection 'x' (1234) successfully added.\n").as_deref(), Some("1234"));
        assert_eq!(uuid_of("nothing here\n"), None);
        assert_eq!(failure_of("\nError: import failed: bad file\nmore\n").message, "import failed: bad file");
        assert_eq!(failure_of("Error: failed to find VPN plugin for openvpn.\n").name, NO_PLUGIN);
    }

    #[test]
    fn other_methods_and_other_arguments_are_refused_at_once() {
        let mut request = Request {
            bus: 1,
            service: SERVICE.into(),
            path: "/".into(),
            interface: SERVICE.into(),
            method: "Other".into(),
            args: vec![Value::Str("/x.ovpn".into())],
        };
        assert_eq!(checked(&request).unwrap_err().name, UNKNOWN_METHOD);
        request.method = METHOD.into();
        request.args = vec![Value::UInt32(1)];
        assert_eq!(checked(&request).unwrap_err().name, INVALID_ARGS);
        request.args = vec![Value::Str("/x.ovpn".into())];
        assert_eq!(checked(&request).unwrap(), "/x.ovpn");
    }

    #[test]
    fn a_headless_run_refuses_the_import_with_its_reason() {
        let reply = headless_reply();
        assert_eq!(reply.name, DISCONNECTED);
        assert!(reply.message.contains("headless"));
    }
}
