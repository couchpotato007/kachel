//! `kachel/brightness` at the CLI seam with the real backlight (ADR 0114, #291 part A). Each test starts a private system bus
//! with a small stand-in of logind (`org.freedesktop.login1`, `SetBrightness`), and a directory of the backlight under
//! `KACHEL_BACKLIGHT_DIR`. The stand-in writes an accepted level into the display's `brightness` file, as the kernel does,
//! and it refuses with `AccessDenied` when it is told to. The program is a `kachel run` that sets a display and prints the
//! answer and the value that it reads after it. The session bus is a path that does not exist.

mod common;

use std::fs;
use std::future::poll_fn;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Command;
use std::thread;

use common::bus::PrivateBus;
use common::NO_BUS;
use zbus::export::futures_core::Stream;
use zbus::{Connection, MessageStream};

/// The logind of the test: it accepts `SetBrightness` and writes the level, or refuses every call.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Logind {
    Accept,
    Refuse,
}

/// The stand-in of logind on `bus`: it owns `org.freedesktop.login1`, and it is ready when this returns. Each call is
/// appended to `log` as `METHOD KIND NAME LEVEL`.
fn start_logind(bus: &PrivateBus, mode: Logind, backlight: PathBuf, log: PathBuf) {
    let address = bus.address.clone();
    let (ready, started) = std::sync::mpsc::channel();
    thread::spawn(move || {
        zbus::block_on(async move {
            let connection =
                zbus::connection::Builder::address(address.as_str()).build().await.expect("the stand-in connects");
            connection
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "RequestName",
                    &("org.freedesktop.login1".to_string(), 0u32),
                )
                .await
                .expect("the stand-in owns its name");
            ready.send(()).expect("the test waits for the stand-in");
            serve(connection, mode, backlight, log).await;
        });
    });
    started.recv_timeout(std::time::Duration::from_secs(2)).expect("the stand-in is ready within 2 s");
}

/// Answers the calls of the stand-in one by one.
async fn serve(connection: Connection, mode: Logind, backlight: PathBuf, log: PathBuf) {
    let mut stream = MessageStream::from(&connection);
    while let Some(message) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
        let Ok(message) = message else { return };
        let header = message.header();
        if message.message_type() != zbus::message::Type::MethodCall {
            continue;
        }
        if header.member().map(|m| m.as_str()) != Some("SetBrightness") {
            continue;
        }
        let (kind, name, level): (String, String, u32) = message.body().deserialize().expect("the arguments are read");
        append(&log, &format!("SetBrightness {kind} {name} {level}"));
        match mode {
            Logind::Accept => {
                fs::write(backlight.join(&name).join("brightness"), level.to_string()).expect("the level is written");
                connection.reply(&header, &()).await.expect("the answer is sent");
            }
            Logind::Refuse => {
                connection
                    .reply_error(&header, "org.freedesktop.DBus.Error.AccessDenied", &"Access denied")
                    .await
                    .expect("the error is sent");
            }
        }
    }
}

fn append(path: &Path, line: &str) {
    let mut file = fs::OpenOptions::new().create(true).append(true).open(path).expect("the log opens");
    writeln!(file, "{line}").expect("the log is written");
}

/// The program: it reads the value, sets the intel display to 0.5, and prints the answer with the value read after it.
const PROGRAM: &str = r#"import "kachel/brightness"

fn value(): string
  match brightness.display()
    Some(d) => "{d.value}"
    None => "none"
  end
end

fn show(r: Result[(), brightness.Problem])
  match r
    Ok(_) => print("answer ok {value()}")
    Err(problem) => print("answer {problem.text} {value()}")
  end
end

pub fn main()
  print("start {value()}")
  brightness.set("intel_backlight", 0.5, show)
end
"#;

/// A directory of the test with the program, and a backlight with one display at `level` of 1000.
fn setup(name: &str, level: Option<&str>) -> (PathBuf, PathBuf) {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("brightness_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let backlight = dir.join("backlight");
    fs::create_dir_all(&backlight).expect("the backlight directory");
    if let Some(level) = level {
        let display = backlight.join("intel_backlight");
        fs::create_dir_all(&display).expect("the display");
        fs::write(display.join("brightness"), level).expect("brightness");
        fs::write(display.join("max_brightness"), "1000").expect("max");
        fs::write(display.join("type"), "raw").expect("type");
    }
    fs::write(dir.join("main.kl"), PROGRAM).expect("the program is written");
    (dir, backlight)
}

/// Runs the program headless with the real D-Bus (the system bus is `system`) and the real backlight.
fn run(dir: &Path, system: &str, backlight: &Path) -> (String, i32) {
    let output = Command::new(env!("CARGO_BIN_EXE_kachel"))
        .env("VK_ICD_FILENAMES", common::lavapipe_icd())
        .args(["run", "--headless", "--real", "dbus", "--real", "brightness", "main.kl"])
        .env("DBUS_SYSTEM_BUS_ADDRESS", system)
        .env("DBUS_SESSION_BUS_ADDRESS", NO_BUS)
        .env("KACHEL_BACKLIGHT_DIR", backlight)
        .env("KACHEL_DRM_DIR", dir.join("drm"))
        .env_remove("NIRI_SOCKET")
        .env_remove("WAYLAND_DISPLAY")
        .current_dir(dir)
        .output()
        .expect("kachel runs");
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    (format!("{}{stderr}", String::from_utf8_lossy(&output.stdout)), output.status.code().unwrap_or(-1))
}

#[test]
fn a_set_is_sent_to_logind_with_the_level_and_the_reading_after_it_is_the_new_value() {
    let mut bus = PrivateBus::start();
    let (dir, backlight) = setup("accepted", Some("400"));
    let log = dir.join("logind.log");
    start_logind(&bus, Logind::Accept, backlight.clone(), log.clone());
    let system = bus.address.clone();
    let (out, code) = run(&dir, &system, &backlight);
    assert_eq!(code, 0, "the run ends normally: {out}");
    assert_eq!(out, "start 0.4\nanswer ok 0.5\n", "the value before the set, then the answer and the new value");
    assert_eq!(
        fs::read_to_string(&log).expect("the stand-in logged its call"),
        "SetBrightness backlight intel_backlight 500\n",
        "the arguments are the kind, the name and the level"
    );
    assert_eq!(fs::read_to_string(backlight.join("intel_backlight/brightness")).expect("read"), "500");
    bus.stop();
}

#[test]
fn a_refusal_of_logind_is_the_answer_and_the_value_stays_the_kernels() {
    let mut bus = PrivateBus::start();
    let (dir, backlight) = setup("refused", Some("400"));
    start_logind(&bus, Logind::Refuse, backlight.clone(), dir.join("logind.log"));
    let system = bus.address.clone();
    let (out, code) = run(&dir, &system, &backlight);
    assert_eq!(code, 0, "a refusal does not change the exit code: {out}");
    assert_eq!(out, "start 0.4\nanswer logind refused: Access denied 0.4\n");
    assert_eq!(
        fs::read_to_string(backlight.join("intel_backlight/brightness")).expect("read"),
        "400",
        "nothing was written"
    );
    bus.stop();
}

#[test]
fn no_logind_on_the_bus_is_an_error_of_the_set() {
    let mut bus = PrivateBus::start();
    let (dir, backlight) = setup("no_logind", Some("400"));
    let system = bus.address.clone();
    let (out, code) = run(&dir, &system, &backlight);
    assert_eq!(code, 0, "{out}");
    assert!(out.starts_with("start 0.4\nanswer logind refused: "), "the set is answered with an error: {out}");
    assert!(out.ends_with(" 0.4\n"), "the value stays: {out}");
    bus.stop();
}

#[test]
fn a_run_without_a_backlight_has_no_display_and_the_set_names_it() {
    let mut bus = PrivateBus::start();
    let (dir, backlight) = setup("none", None);
    let system = bus.address.clone();
    let (out, code) = run(&dir, &system, &backlight);
    assert_eq!(code, 0, "{out}");
    assert_eq!(out, "start none\nanswer there is no display with the name \"intel_backlight\" none\n");
    bus.stop();
}

#[test]
fn the_log_file_of_the_fake_has_the_accepted_set() {
    let (dir, _) = setup("fake_log", None);
    fs::write(dir.join("fake.json"), r#"{"displays": [{"name": "intel_backlight", "brightness": 400, "max": 1000}]}"#)
        .expect("the fake is written");
    let output = Command::new(env!("CARGO_BIN_EXE_kachel"))
        .args(["run", "--headless", "--fake", "brightness=fake.json", "--fake-log", "sets.log", "main.kl"])
        .env("DBUS_SYSTEM_BUS_ADDRESS", NO_BUS)
        .env("DBUS_SESSION_BUS_ADDRESS", NO_BUS)
        .env_remove("NIRI_SOCKET")
        .env_remove("WAYLAND_DISPLAY")
        .current_dir(&dir)
        .output()
        .expect("kachel runs");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "start 0.4\nanswer ok 0.5\n");
    assert_eq!(
        fs::read_to_string(dir.join("sets.log")).expect("the log is there"),
        "{\"Brightness\":{\"name\":\"intel_backlight\",\"level\":500}}\n"
    );
}

/// The program of the kinds: it sets `value` on the display `name` and prints the kind of the answer, then its text.
fn kind_program(name: &str, value: &str) -> String {
    format!(
        r#"import "kachel/brightness"

fn kind(k: brightness.Kind): string
  match k
    brightness.Missing => "Missing"
    brightness.NotAllowed => "NotAllowed"
    brightness.TimedOut => "TimedOut"
    brightness.Refused => "Refused"
    brightness.NoDisplay => "NoDisplay"
    brightness.Invalid => "Invalid"
  end
end

fn show(r: Result[(), brightness.Problem])
  match r
    Ok(_) => print("answer ok")
    Err(problem) => print("answer {{kind(problem.kind)}} {{problem.text}}")
  end
end

pub fn main()
  brightness.set("{name}", {value}, show)
end
"#
    )
}

#[test]
fn each_kind_of_failure_is_the_kind_of_its_answer() {
    let mut bus = PrivateBus::start();
    let (dir, backlight) = setup("kinds_missing", Some("400"));
    let system = bus.address.clone();
    fs::write(dir.join("main.kl"), kind_program("intel_backlight", "0.5")).expect("the program");
    let (out, code) = run(&dir, &system, &backlight);
    assert_eq!(code, 0, "{out}");
    assert!(out.starts_with("answer Missing logind refused: "), "no logind is Missing: {out}");
    bus.stop();

    let mut bus = PrivateBus::start();
    let (dir, backlight) = setup("kinds_denied", Some("400"));
    start_logind(&bus, Logind::Refuse, backlight.clone(), dir.join("logind.log"));
    let system = bus.address.clone();
    fs::write(dir.join("main.kl"), kind_program("intel_backlight", "0.5")).expect("the program");
    let (out, code) = run(&dir, &system, &backlight);
    assert_eq!(code, 0, "{out}");
    assert_eq!(out, "answer NotAllowed logind refused: Access denied\n", "a denied call is NotAllowed");
    bus.stop();

    let mut bus = PrivateBus::start();
    let (dir, backlight) = setup("kinds_local", Some("400"));
    let system = bus.address.clone();
    fs::write(dir.join("main.kl"), kind_program("nothing", "0.5")).expect("the program");
    let (out, _) = run(&dir, &system, &backlight);
    assert_eq!(out, "answer NoDisplay there is no display with the name \"nothing\"\n");
    fs::write(dir.join("main.kl"), kind_program("intel_backlight", "0.0 / 0.0")).expect("the program");
    let (out, _) = run(&dir, &system, &backlight);
    assert_eq!(out, "answer Invalid the brightness is not a number\n");
    bus.stop();
}

#[test]
fn a_display_names_the_connector_it_is_linked_to() {
    let mut bus = PrivateBus::start();
    let (dir, backlight) = setup("output", Some("400"));
    std::os::unix::fs::symlink("../../drm/card0-eDP-1", backlight.join("intel_backlight/device")).expect("the link");
    let system = bus.address.clone();
    fs::write(
        dir.join("main.kl"),
        r#"import "kachel/brightness"

fn output_text(d: brightness.Display): string
  match d.output
    Some(o) => "output {o}"
    None => "output none"
  end
end

pub fn main()
  match brightness.display()
    Some(d) => print(output_text(d))
    None => print("none")
  end
end
"#,
    )
    .expect("the program");
    let (out, code) = run(&dir, &system, &backlight);
    assert_eq!(code, 0, "{out}");
    assert_eq!(out, "output eDP-1\n");
    bus.stop();
}
