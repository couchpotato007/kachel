//! `power.log_out` of the sample bar (#299) at the CLI seam. Kachel has no quit action in `kachel/niri`, so the package runs
//! `niri msg action quit --skip-confirmation` as a process. Each test puts ONE directory on `PATH`, with a script `niri` that
//! writes its arguments to a file (and, in the second test, ends with 1 and a line on stderr). `NIRI_SOCKET` is removed, so a
//! real niri is never reached. A golden case cannot do this: it has no fake for processes.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::bus::{line_starting, run_streaming, PrivateBus};
use common::NO_BUS;

/// The package `power` of the sample bar, as the program imports it: the file itself, not a copy kept by hand.
const POWER: &str = include_str!("../../../examples/bar/power/power.kl");

/// The program: it asks for the end of the session and prints the answer.
const PROGRAM: &str = r#"import "power"

fn show(r: Result[(), string])
  match r
    Ok(_) => print("answer ok")
    Err(reason) => print("answer {reason}")
  end
end

pub fn main()
  power.log_out(show)
end
"#;

/// The program of the control center's two clicks on "Log out" (#300): the first one asks, the second one acts.
const PROGRAM_TWICE: &str = r#"import "power"

fn show(r: Result[(), string])
  match r
    Ok(_) => print("answer ok")
    Err(reason) => print("answer {reason}")
  end
end

pub fn main()
  let ask = power.session_click("", "log_out", show)
  print("asked {ask}")
  power.session_click(ask, "log_out", show)
end
"#;

/// A directory of the test with the program, the package, and a directory `bin` with a script `niri`.
fn setup(name: &str, script: &str) -> (PathBuf, PathBuf) {
    setup_program(name, script, PROGRAM)
}

/// As `setup`, with the program `program` as `main.kl`.
fn setup_program(name: &str, script: &str, program: &str) -> (PathBuf, PathBuf) {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("power_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).expect("the bin directory");
    fs::create_dir_all(dir.join("power")).expect("the package directory");
    fs::write(dir.join("power/power.kl"), POWER).expect("the package is written");
    fs::write(dir.join("main.kl"), program).expect("the program is written");
    let niri = bin.join("niri");
    fs::write(&niri, script).expect("the script is written");
    fs::set_permissions(&niri, fs::Permissions::from_mode(0o755)).expect("the script is executable");
    (dir, bin)
}

/// Runs the program headless, with `PATH` set to `bin` only.
fn run(dir: &Path, bin: &Path) -> (String, i32) {
    let output = Command::new(env!("CARGO_BIN_EXE_kachel"))
        .env("VK_ICD_FILENAMES", common::lavapipe_icd())
        .args(["run", "--headless", "main.kl"])
        .env("PATH", bin)
        .env("DBUS_SYSTEM_BUS_ADDRESS", NO_BUS)
        .env("DBUS_SESSION_BUS_ADDRESS", NO_BUS)
        .env_remove("NIRI_SOCKET")
        .env_remove("WAYLAND_DISPLAY")
        .current_dir(dir)
        .output()
        .expect("kachel runs");
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    (format!("{}{stderr}", String::from_utf8_lossy(&output.stdout)), output.status.code().unwrap_or(-1))
}

#[test]
fn log_out_runs_niri_msg_quit_with_skip_confirmation_and_answers_ok() {
    // The script writes to the absolute path of `bin`: `$0` is only `niri` when the shell is started through `PATH`.
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("power_ok_{}", std::process::id()));
    let bin = dir.join("bin");
    let script = format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nexit 0\n", bin.join("args.txt").display());
    let (dir, bin) = setup("ok", &script);
    let (out, code) = run(&dir, &bin);
    assert_eq!(code, 0, "the run ends normally: {out}");
    assert_eq!(out, "answer ok\n");
    assert_eq!(
        fs::read_to_string(bin.join("args.txt")).expect("the stand-in niri was run"),
        "msg\naction\nquit\n--skip-confirmation\n",
        "the arguments of niri are the quit action, without the confirmation"
    );
}

/// The first click on "Log out" only asks: niri is not run. The second click runs it once, and its answer comes.
#[test]
fn the_second_click_on_log_out_runs_niri_once() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("power_twice_{}", std::process::id()));
    let script = format!("#!/bin/sh\necho run >> '{}'\nexit 0\n", dir.join("bin/runs.txt").display());
    let (dir, bin) = setup_program("twice", &script, PROGRAM_TWICE);
    let (out, code) = run(&dir, &bin);
    assert_eq!(code, 0, "the run ends normally: {out}");
    assert_eq!(out, "asked log_out\nanswer ok\n", "the first click asks, the second one answers");
    assert_eq!(fs::read_to_string(bin.join("runs.txt")).expect("niri was run").lines().count(), 1, "niri runs once");
}

#[test]
fn log_out_with_a_failing_niri_answers_its_first_stderr_line() {
    let (dir, bin) = setup("fails", "#!/bin/sh\necho \"no session here\" >&2\necho \"more\" >&2\nexit 1\n");
    let (out, code) = run(&dir, &bin);
    assert_eq!(code, 0, "a refusal does not change the exit code: {out}");
    assert_eq!(out, "answer no session here\n");
}

/// The profile is set on a machine without the service: the answer is the reason, in one line.
#[test]
fn setting_a_profile_without_the_service_answers_the_reason() {
    let (dir, bin) = setup("no_profiles", "#!/bin/sh\nexit 1\n");
    fs::write(dir.join("main.kl"), PROGRAM.replace("power.log_out(show)", "power.set_profile(\"balanced\", show)"))
        .expect("the program is written");
    fs::write(dir.join("dbus.json"), "{}").expect("the fake is written");
    let output = Command::new(env!("CARGO_BIN_EXE_kachel"))
        .args(["run", "--fake", "dbus=dbus.json", "main.kl"])
        .env("PATH", &bin)
        .env_remove("NIRI_SOCKET")
        .current_dir(&dir)
        .output()
        .expect("kachel runs");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "answer power profile refused: no service `org.freedesktop.UPower.PowerProfiles` on the system bus\n"
    );
}

/// The shell is the notification service itself, so a warning is a call of the shell to its own object. The fake does not
/// deliver such a call; on a real bus it arrives, and the notification is shown.
#[test]
fn a_notification_that_the_shell_sends_to_itself_is_shown() {
    let bus = PrivateBus::start();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("power_self_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("the directory");
    let program = r#"import "kachel/dbus"
import "kachel/notifications"
import "std/array"
import "std/time"

fn warn()
  dbus.call({bus = dbus.Session, service = "org.freedesktop.Notifications", path = "/org/freedesktop/Notifications",
    interface = "org.freedesktop.Notifications"},
    "Notify", [dbus.Str("Power"), dbus.UInt32(0), dbus.Str(""), dbus.Str("Battery low"), dbus.Str("20% left"), dbus.Array("s", []),
      dbus.Dict("s", "v", [(dbus.Str("urgency"), dbus.Variant(dbus.Byte(1)))]), dbus.Int32(-1)],
    fn(r) print("shown {array.map(notifications.shown(), fn(n) n.title end)}") end)
end

pub fn main()
  notifications.start(notifications.defaults())
  time.after(500ms, warn)
end
"#;
    fs::write(dir.join("main.kl"), program).expect("the program is written");
    let (mut child, lines) = run_streaming(&dir, &bus.address, &[]);
    assert_eq!(line_starting(&lines, "shown "), "shown [\"Battery low\"]");
    let _ = child.kill();
    let _ = child.wait();
}
