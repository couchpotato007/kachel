//! The session lock on a nested niri (ADR 0117, #307): `kachel-lock-test`, which checks the password `lock-test-7` with a fake
//! checker, locks the nested niri that the test started, and must hide the window of `kachel-lock-window`. Every lock starts
//! through `lock_command` on the setup of the test, and no test calls PAM or types a password to the released `kachel lock`.

#[path = "../../kachel-cli/tests/common/nested.rs"]
#[allow(dead_code)]
mod nested;

use std::fs::{self, File};
use std::future::poll_fn;
use std::path::Path;
use std::pin::Pin;
use std::process::{ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

use nested::*;
use std::process::Command;
use zbus::export::futures_core::Stream;
use zbus::MessageStream;

// The headless sway of the sway test (#307, C): the same module as the sway tests use, included alone (it needs nothing else).
#[path = "../../kachel-cli/tests/common/sway.rs"]
mod sway;

use sway::Sway;

/// The lock of the tests: `kachel lock` with the fake checker of `kachel-lock-test`.
const LOCK: &str = env!("CARGO_BIN_EXE_kachel-lock-test");
/// The whole `kachel`, which runs the window that the lock must hide.
const WINDOW: &str = env!("CARGO_BIN_EXE_kachel-lock-window");
/// The password of `kachel-lock-test`. It is typed to that binary only.
const PASSWORD: &str = "lock-test-7";
/// A wrong password, typed to the same binary.
const WRONG: &str = "wrong-pass";
/// The background and the field of the fallback (`fallback.kl`: `Fill(#202830)` and `Fill(#2e3742)`).
const BACKGROUND: [u8; 3] = [0x20, 0x28, 0x30];
const FIELD: [u8; 3] = [0x2e, 0x37, 0x42];
/// The refusal text of the fallback is below the field: its band, and whether a pixel of it is bright text.
const NOTE_BAND: (usize, usize, usize, usize) = (560, 410, 160, 30);

/// The longest one wait of this file may take.
const LIMIT: Duration = Duration::from_secs(20);

/// A screenshot of `output` as a PPM file: its width and its RGB bytes.
fn picture(setup: &NestedNiri, output: &str, file: &Path) -> (usize, Vec<u8>) {
    screenshot(setup, output, file);
    let bytes = fs::read(file).expect("the screenshot is read");
    let (width, _, data) = read_ppm(&bytes);
    (width, data.to_vec())
}

/// Polls screenshots of `output` until `accept` holds for one; panics with `what` after `LIMIT`.
fn wait_for_picture(
    setup: &NestedNiri,
    output: &str,
    file: &Path,
    what: &str,
    accept: impl Fn(usize, &[u8]) -> bool,
) -> (usize, Vec<u8>) {
    let deadline = Instant::now() + LIMIT;
    loop {
        let (width, data) = picture(setup, output, file);
        if accept(width, &data) {
            return (width, data);
        }
        assert!(Instant::now() < deadline, "{what} on the nested niri");
        sleep(Duration::from_millis(200));
    }
}

/// The pixels of a picture that are the red of `BRIGHT_WINDOW`.
fn red_count(data: &[u8]) -> usize {
    data.as_chunks::<3>().0.iter().filter(|p| near(**p, [255, 0, 0])).count()
}

/// Whether the centre of the output is the red of `BRIGHT_WINDOW`.
fn red_centre(width: usize, data: &[u8]) -> bool {
    near(pixel(data, width, OUTPUT_SIZE.0 as usize / 2, OUTPUT_SIZE.1 as usize / 2), [255, 0, 0])
}

/// `kachel-lock-test` on the setup, with its log of the time to `locked` (`KACHEL_LOCK_LOG=1`) in `dir/lock.err`. The
/// process ends when the returned guard is dropped.
fn lock_start(setup: &NestedNiri, dir: &Path) -> Killed {
    lock_start_on(setup, dir, None)
}

/// `lock_start`, with `system` as the system bus of the lock when given (a bus of the test; the setup's is a dead socket).
fn lock_start_on(setup: &NestedNiri, dir: &Path, system: Option<&str>) -> Killed {
    fs::create_dir_all(dir).expect("the directory of the lock is created");
    let mut command = lock_command(setup, LOCK);
    if let Some(system) = system {
        command.env("DBUS_SYSTEM_BUS_ADDRESS", system);
    }
    let child = command
        .env("KACHEL_LOCK_LOG", "1")
        .stdout(Stdio::from(File::create(dir.join("lock.out")).expect("the stdout log is created")))
        .stderr(Stdio::from(File::create(dir.join("lock.err")).expect("the stderr log is created")))
        .spawn()
        .expect("kachel-lock-test starts");
    Killed(child)
}

/// The N of the line `lock: locked after N ms` in the log `err`, once it is there.
fn locked_after(err: &Path) -> u64 {
    let deadline = Instant::now() + LIMIT;
    loop {
        let text = fs::read_to_string(err).unwrap_or_default();
        let found = text
            .split("lock: locked after ")
            .nth(1)
            .and_then(|rest| rest.split(" ms").next())
            .and_then(|ms| ms.trim().parse::<u64>().ok());
        if let Some(ms) = found {
            return ms;
        }
        assert!(Instant::now() < deadline, "the lock does not print its time to locked: {}", tail(err));
        sleep(Duration::from_millis(50));
    }
}

/// Types the password and Return into the lock, then waits (5 s) for the lock to end with 0: a granted check ends it.
fn unlock(setup: &NestedNiri, lock: &mut Killed) {
    type_text(setup, PASSWORD);
    let status = setup.command("wtype").args(["-k", "Return"]).status().expect("wtype runs");
    assert!(status.success(), "wtype -k Return ends with {status}");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match lock.0.try_wait() {
            Ok(Some(status)) => {
                assert!(status.success(), "the lock ends with {status} after the password");
                return;
            }
            Ok(None) => {}
            Err(why) => panic!("the lock cannot be waited for: {why}"),
        }
        assert!(Instant::now() < deadline, "the lock does not end 5 s after the password");
        sleep(Duration::from_millis(50));
    }
}

/// (b): the lock hides the bright window, and the fallback is drawn: no red left, the background and a field pixel.
#[test]
fn a_lock_hides_the_window_and_draws_the_fallback_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("lock-hides");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let window = start_window(&setup, WINDOW, &base.join("window"));
    let (width, data) = picture(&setup, &output, &base.join("before.ppm"));
    assert!(red_centre(width, &data), "the window is on the screen before the lock");

    let lock = lock_start(&setup, &base.join("lock"));
    let ms = locked_after(&base.join("lock/lock.err"));
    let (width, data) =
        wait_for_picture(&setup, &output, &base.join("after.ppm"), "the fallback is drawn", |width, data| {
            red_count(data) == 0 && near(pixel(data, width, 5, 5), BACKGROUND)
        });
    assert!(near(pixel(&data, width, 5, 5), BACKGROUND), "the background of the fallback is drawn");
    assert!(near(pixel(&data, width, 500, 400), FIELD), "the field of the fallback is drawn");
    println!("lock: locked after {ms} ms (b)");
    drop(lock);
    drop(window);
    drop(setup);
    remove_test_dir(&base);
}

/// (c): three locks in a row each print their time to `locked` below 500 ms; each is unlocked with the password, and the
/// window is back after it.
#[test]
fn a_lock_is_locked_under_500_ms_three_times_in_a_row_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("lock-ms");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let window = start_window(&setup, WINDOW, &base.join("window"));
    let mut numbers = Vec::new();
    for run in 1..=3 {
        let dir = base.join(format!("run{run}"));
        let mut lock = lock_start(&setup, &dir);
        let ms = locked_after(&dir.join("lock.err"));
        numbers.push(ms);
        assert!(ms < 500, "run {run}: the lock is locked after {ms} ms, not under 500");
        wait_for_picture(&setup, &output, &base.join("probe.ppm"), "the fallback is drawn", |width, data| {
            red_count(data) == 0 && near(pixel(data, width, 5, 5), BACKGROUND)
        });
        unlock(&setup, &mut lock);
        wait_for_picture(&setup, &output, &base.join("probe.ppm"), "the window is back after the unlock", red_centre);
    }
    println!("lock: locked after {numbers:?} ms (c, three runs)");
    drop(window);
    drop(setup);
    remove_test_dir(&base);
}

/// Whether the refusal text is drawn in `NOTE_BAND`: a bright pixel of it (the text is `#d8dee9`, the background is dark).
fn note_shown(width: usize, data: &[u8]) -> bool {
    let (x, y, w, h) = NOTE_BAND;
    (y..y + h)
        .any(|row| (x..x + w).any(|col| pixel(data, width, col, row).iter().map(|c| *c as u32).sum::<u32>() > 300))
}

/// The child of the process `pid` (the lock, under `timeout`), from `/proc`.
fn child_of(pid: u32) -> Option<u32> {
    let text = fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).ok()?;
    text.split_whitespace().next()?.parse().ok()
}

/// (d): a wrong password is refused and the window stays hidden, the lock still runs and shows the refusal; then the right one
/// ends the lock with 0 and the window is back. Neither password is in the output of the lock.
#[test]
fn a_wrong_password_is_refused_and_the_right_one_unlocks_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("lock-password");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let window = start_window(&setup, WINDOW, &base.join("window"));
    let mut lock = lock_start(&setup, &base.join("lock"));
    wait_for_picture(&setup, &output, &base.join("probe.ppm"), "the fallback is drawn", |width, data| {
        red_count(data) == 0 && near(pixel(data, width, 5, 5), BACKGROUND)
    });

    type_text(&setup, WRONG);
    let status = setup.command("wtype").args(["-k", "Return"]).status().expect("wtype runs");
    assert!(status.success(), "wtype -k Return ends with {status}");
    wait_for_picture(&setup, &output, &base.join("refused.ppm"), "the refusal is shown", |width, data| {
        note_shown(width, data) && red_count(data) == 0
    });
    assert!(matches!(lock.0.try_wait(), Ok(None)), "the lock still runs after a wrong password");

    unlock(&setup, &mut lock);
    wait_for_picture(
        &setup,
        &output,
        &base.join("probe.ppm"),
        "the window is back after the right password",
        red_centre,
    );
    for file in ["lock.out", "lock.err"] {
        let text = fs::read(base.join("lock").join(file)).expect("the log of the lock is read");
        let text = String::from_utf8_lossy(&text);
        assert!(!text.contains(PASSWORD) && !text.contains(WRONG), "{file} of the lock holds no password");
    }
    drop(window);
    drop(setup);
    remove_test_dir(&base);
}

/// (e): SIGTERM to a lock that holds ends its process, and the compositor keeps the lock: the window stays hidden.
#[test]
fn sigterm_to_a_holding_lock_keeps_the_window_hidden_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("lock-term");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let window = start_window(&setup, WINDOW, &base.join("window"));
    let mut lock = lock_start(&setup, &base.join("lock"));
    wait_for_picture(&setup, &output, &base.join("probe.ppm"), "the fallback is drawn", |width, data| {
        red_count(data) == 0 && near(pixel(data, width, 5, 5), BACKGROUND)
    });
    let deadline = Instant::now() + LIMIT;
    let child = loop {
        if let Some(child) = child_of(lock.0.id()) {
            break child;
        }
        assert!(Instant::now() < deadline, "the lock has no child process under timeout");
        sleep(Duration::from_millis(50));
    };
    // SAFETY: `child` is the lock process that this test started (a child of its `timeout`), and SIGTERM is sent to it alone.
    unsafe { libc::kill(child as libc::pid_t, libc::SIGTERM) };
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(Some(_)) = lock.0.try_wait() {
            break;
        }
        assert!(Instant::now() < deadline, "the lock does not end 5 s after SIGTERM");
        sleep(Duration::from_millis(50));
    }
    sleep(Duration::from_secs(1));
    let (width, data) = picture(&setup, &output, &base.join("after-term.ppm"));
    assert_eq!(red_count(&data), 0, "the window stays hidden after the lock process ends");
    assert!(!red_centre(width, &data));
    drop(lock);
    drop(window);
    drop(setup);
    remove_test_dir(&base);
}

/// The stand-in of logind on the bus at `address`: it owns `org.freedesktop.login1`, accepts each `SetLockedHint` and sends its
/// value (`true` or `false`) to the receiver. It is ready when this returns.
fn start_logind(address: &str) -> mpsc::Receiver<String> {
    let address = address.to_string();
    let (calls, received) = mpsc::channel();
    let (ready, started) = mpsc::channel();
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
            let mut stream = MessageStream::from(&connection);
            while let Some(message) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
                let Ok(message) = message else { return };
                if message.message_type() != zbus::message::Type::MethodCall {
                    continue;
                }
                let header = message.header();
                if header.member().map(|m| m.as_str()) != Some("SetLockedHint") {
                    continue;
                }
                let (value,): (bool,) = message.body().deserialize().expect("the argument is read");
                let _ = calls.send(value.to_string());
                connection.reply(&header, &()).await.expect("the answer is sent");
            }
        });
    });
    started.recv_timeout(Duration::from_secs(2)).expect("the stand-in is ready within 2 s");
    received
}

/// Waits until the lock process has ended, at most `LIMIT`, and returns its status.
fn wait_exit(lock: &mut Killed, what: &str) -> ExitStatus {
    let deadline = Instant::now() + LIMIT;
    loop {
        match lock.0.try_wait() {
            Ok(Some(status)) => return status,
            Ok(None) => {}
            Err(why) => panic!("the lock cannot be waited for: {why}"),
        }
        assert!(Instant::now() < deadline, "{what}");
        sleep(Duration::from_millis(50));
    }
}

/// The screenshot shows the fallback: no red, and the background at the corner.
fn fallback_drawn(setup: &NestedNiri, output: &str, file: &Path) {
    wait_for_picture(setup, output, file, "the fallback is drawn", |width, data| {
        red_count(data) == 0 && near(pixel(data, width, 5, 5), BACKGROUND)
    });
}

/// (f): the LockedHint is `true` while the session holds and `false` once the password has unlocked it; no other value comes.
#[test]
fn the_lock_hint_is_true_while_locked_and_false_after_the_unlock_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("lock-hint");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let window = start_window(&setup, WINDOW, &base.join("window"));
    let bus = SystemBus::start(&base.join("bus"));
    let calls = start_logind(&bus.address);
    let mut lock = lock_start_on(&setup, &base.join("lock"), Some(&bus.address));
    locked_after(&base.join("lock/lock.err"));
    fallback_drawn(&setup, &output, &base.join("probe.ppm"));
    let locked = calls.recv_timeout(Duration::from_secs(5)).expect("the hint is sent while the session is locked");
    assert_eq!(locked, "true");
    assert!(calls.try_recv().is_err(), "no other hint while the session holds");

    unlock(&setup, &mut lock);
    let unlocked = calls.recv_timeout(Duration::from_secs(2)).expect("the hint is sent after the unlock");
    assert_eq!(unlocked, "false");
    let err = fs::read_to_string(base.join("lock/lock.err")).unwrap_or_default();
    assert!(!err.contains("LockedHint"), "the hint fails silently on a bus that answers: {err}");
    drop(window);
    drop(setup);
    remove_test_dir(&base);
}

/// (g): while one lock holds, a second `kachel-lock-test` ends with 1 and E0520; the window stays hidden, and the first lock
/// still takes the password and unlocks.
#[test]
fn a_second_lock_is_refused_while_one_holds_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("lock-second");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let window = start_window(&setup, WINDOW, &base.join("window"));
    let mut first = lock_start(&setup, &base.join("first"));
    locked_after(&base.join("first/lock.err"));
    fallback_drawn(&setup, &output, &base.join("probe.ppm"));

    let mut second = lock_start(&setup, &base.join("second"));
    let status = wait_exit(&mut second, "the second lock does not end within 20 s");
    assert_eq!(status.code(), Some(1), "the second lock ends with 1");
    let text = [base.join("second/lock.out"), base.join("second/lock.err")]
        .iter()
        .map(|file| fs::read_to_string(file).unwrap_or_default())
        .collect::<String>();
    assert!(text.contains("error[E0520]"), "the second lock says E0520: {text}");
    let (width, data) = picture(&setup, &output, &base.join("second.ppm"));
    assert_eq!(red_count(&data), 0, "the window stays hidden while the first lock holds");
    assert!(!red_centre(width, &data));

    unlock(&setup, &mut first);
    wait_for_picture(&setup, &output, &base.join("probe.ppm"), "the window is back after the unlock", red_centre);
    drop(window);
    drop(setup);
    remove_test_dir(&base);
}

/// (h): a SIGKILL to the child that holds the lock leaves the session locked: the parent starts the fallback in its place, the
/// window stays hidden, the password unlocks it, and the exit is 0 (ADR 0117, #309).
#[test]
fn a_killed_lock_keeps_the_window_hidden_and_the_fallback_unlocks_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("lock-kill");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let window = start_window(&setup, WINDOW, &base.join("window"));
    let mut first = lock_start(&setup, &base.join("first"));
    locked_after(&base.join("first/lock.err"));
    fallback_drawn(&setup, &output, &base.join("probe.ppm"));
    let (_, child) = lock_pids(&first);
    signal(child, libc::SIGKILL);
    // The killed lock and the new one draw the same picture, so the log tells when the new one holds the session, and only a
    // picture taken after that is its own. A password that is typed earlier reaches nobody.
    let log = base.join("first/lock.err");
    picture_until(
        &setup,
        &output,
        &base.join("after-kill.ppm"),
        "a new lock replaces the killed one",
        |_, data| {
            red_count(data) == 0 && fs::read_to_string(&log).unwrap_or_default().matches("locked after").count() == 2
        },
        |_, data| red_count(data) == 0,
    );
    fallback_drawn(&setup, &output, &base.join("probe.ppm"));
    unlock(&setup, &mut first);
    wait_for_picture(&setup, &output, &base.join("probe.ppm"), "the window is back after the unlock", red_centre);
    let err = fs::read_to_string(base.join("first/lock.err")).unwrap_or_default();
    assert!(err.contains("the process ended by signal 9"), "the warning names the signal: {err}");
    drop(window);
    drop(setup);
    remove_test_dir(&base);
}

/// `lock_command` for a headless sway that the test started: the display and runtime directory are those of the sway, the
/// socket exists below its directory, and it is not the display of the test process. Both buses are dead sockets below the
/// directory of the sway, so no lock reaches the machine's buses.
fn lock_command_on_sway(sway: &Sway, program: &str) -> Command {
    let socket = sway.dir.join(&sway.display);
    assert!(socket.starts_with(&sway.dir) && socket.exists(), "the socket of the sway exists: {}", socket.display());
    let outer = std::env::var_os("XDG_RUNTIME_DIR")
        .map(|dir| Path::new(&dir).join(std::env::var("WAYLAND_DISPLAY").unwrap_or_default()));
    assert!(outer.as_ref() != Some(&socket), "the lock is not started on the display of the test process");
    let dead = format!("unix:path={}", sway.dir.join("bus-nothing-listens").display());
    let mut command = Command::new("timeout");
    command
        .arg("20")
        .arg(program)
        .env_remove("DISPLAY")
        .env_remove("SWAYSOCK")
        .env("XDG_RUNTIME_DIR", &sway.dir)
        .env("WAYLAND_DISPLAY", &sway.display)
        .env("DBUS_SYSTEM_BUS_ADDRESS", &dead)
        .env("DBUS_SESSION_BUS_ADDRESS", &dead);
    if let Ok(icd) = std::env::var("KACHEL_LAVAPIPE_ICD") {
        command.env("VK_ICD_FILENAMES", icd);
    }
    command
}

/// `lock_start` on the headless sway, with its log of the time to `locked` in `dir`.
fn lock_start_on_sway(sway: &Sway, dir: &Path) -> Killed {
    fs::create_dir_all(dir).expect("the directory of the lock is created");
    let child = lock_command_on_sway(sway, LOCK)
        .env("KACHEL_LOCK_LOG", "1")
        .stdout(Stdio::from(File::create(dir.join("lock.out")).expect("the stdout log is created")))
        .stderr(Stdio::from(File::create(dir.join("lock.err")).expect("the stderr log is created")))
        .spawn()
        .expect("kachel-lock-test starts on the sway");
    Killed(child)
}

/// The names of the outputs of the sway.
fn output_names(sway: &Sway) -> Vec<String> {
    let text = sway.msg(&["-t", "get_outputs"]);
    let json: serde_json::Value = serde_json::from_str(&text).expect("swaymsg prints JSON");
    json.as_array()
        .expect("the outputs are an array")
        .iter()
        .filter_map(|output| output["name"].as_str().map(str::to_string))
        .collect()
}

/// Waits until the sway has `count` outputs, at most `LIMIT`.
fn wait_outputs(sway: &Sway, count: usize) {
    let deadline = Instant::now() + LIMIT;
    while output_names(sway).len() != count {
        assert!(Instant::now() < deadline, "the sway has {count} outputs, not {:?}", output_names(sway));
        sleep(Duration::from_millis(100));
    }
}

/// A screenshot of `output` of the sway as a PPM file: its width and its RGB bytes.
fn sway_picture(sway: &Sway, output: &str, file: &Path) -> (usize, Vec<u8>) {
    sway.grim(output, "ppm", file);
    let bytes = fs::read(file).expect("the screenshot is read");
    let (width, _, data) = read_ppm(&bytes);
    (width, data.to_vec())
}

/// Polls screenshots of `output` of the sway until the fallback is drawn on it, at most `LIMIT`.
fn wait_sway_fallback(sway: &Sway, output: &str, file: &Path) {
    let deadline = Instant::now() + LIMIT;
    loop {
        let (width, data) = sway_picture(sway, output, file);
        if red_count(&data) == 0 && near(pixel(&data, width, 5, 5), BACKGROUND) {
            return;
        }
        assert!(Instant::now() < deadline, "the fallback is not drawn on {output} of the sway");
        sleep(Duration::from_millis(200));
    }
}

/// (i) on sway: a lock covers each output, and an output added while the lock holds is covered too (the sway's background is
/// bright red, so a pixel of it on any later screenshot would show it); unplugging that output keeps the lock running; the
/// password unlocks with 0.
#[test]
fn a_lock_covers_each_output_and_one_added_while_locked_on_sway() {
    if !["sway", "grim", "timeout", "wtype"].iter().all(|tool| on_path(tool)) {
        eprintln!("skipped: sway, grim, timeout and wtype are needed; the devshell has them");
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("lock-sway");
    let sway = Sway::start_with(&base.join("sway"), "output * bg #ff0000 solid_color\n");
    sway.msg(&["create_output"]);
    wait_outputs(&sway, 2);
    let first = output_names(&sway);

    let mut lock = lock_start_on_sway(&sway, &base.join("lock"));
    locked_after(&base.join("lock/lock.err"));
    for name in &first {
        wait_sway_fallback(&sway, name, &base.join(format!("{name}.ppm")));
    }

    sway.msg(&["create_output"]);
    wait_outputs(&sway, 3);
    let added =
        output_names(&sway).into_iter().find(|name| !first.contains(name)).expect("the output added while locked");
    wait_sway_fallback(&sway, &added, &base.join("added.ppm"));
    for name in output_names(&sway) {
        wait_sway_fallback(&sway, &name, &base.join(format!("after-{name}.ppm")));
    }

    sway.msg(&["output", added.as_str(), "unplug"]);
    wait_outputs(&sway, 2);
    sleep(Duration::from_secs(1));
    assert!(matches!(lock.0.try_wait(), Ok(None)), "the lock still runs after the added output is unplugged");
    for name in output_names(&sway) {
        wait_sway_fallback(&sway, &name, &base.join(format!("unplugged-{name}.ppm")));
    }

    type_on_sway(&sway, &[PASSWORD]);
    type_on_sway(&sway, &["-k", "Return"]);
    let status = wait_exit(&mut lock, "the lock does not end after the password on sway");
    assert!(status.success(), "the lock ends with {status} after the password on sway");
    drop(sway);
    remove_test_dir(&base);
}

/// `wtype ARGS` on the display of the sway, within ten seconds. `-s 500` waits 500 ms after the keymap, as the sway tests do.
fn type_on_sway(sway: &Sway, args: &[&str]) {
    let status = Command::new("timeout")
        .arg("10")
        .arg("wtype")
        .args(["-s", "500"])
        .args(args)
        .env("XDG_RUNTIME_DIR", &sway.dir)
        .env("WAYLAND_DISPLAY", &sway.display)
        .status()
        .expect("wtype runs");
    assert!(status.success(), "wtype {args:?} failed");
}

/// The colours of the programs of `tests/programs`: the background of `shown` at rest, after a refusal, and while a granted
/// check leaves.
const PROGRAM_GREEN: [u8; 3] = [0x3b, 0x7a, 0x57];
const PROGRAM_PURPLE: [u8; 3] = [0x7a, 0x3b, 0x9a];
const PROGRAM_AMBER: [u8; 3] = [0xd0, 0xa0, 0x40];

/// The directory of the lock program `name` in `tests/programs`: `kachel-lock-test DIR` takes it as its program.
fn program(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/programs").join(name)
}

/// `lock_start` with the program `name` of `tests/programs` as the lock screen (`kachel lock DIR`). The start goes through
/// `lock_command`, as every start of this file does.
fn lock_start_program(setup: &NestedNiri, dir: &Path, name: &str) -> Killed {
    fs::create_dir_all(dir).expect("the directory of the lock is created");
    let child = lock_command(setup, LOCK)
        .arg(program(name))
        .env("KACHEL_LOCK_LOG", "1")
        .stdout(Stdio::from(File::create(dir.join("lock.out")).expect("the stdout log is created")))
        .stderr(Stdio::from(File::create(dir.join("lock.err")).expect("the stderr log is created")))
        .spawn()
        .expect("kachel-lock-test starts with its program");
    Killed(child)
}

/// Whether every pixel of the picture is black.
fn all_black(data: &[u8]) -> bool {
    data.as_chunks::<3>().0.iter().all(|p| *p == [0, 0, 0])
}

/// (1) Keys typed before the lock screen opens reach its field: the program is busy for about 2 s before `lock.screen`, the
/// output is black meanwhile (no window, no fallback), the password and Return typed in that time grant the check, and the
/// lock ends with 0 and the window is back.
#[test]
fn keys_typed_before_the_lock_screen_opens_reach_its_field_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("lock-early");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let window = start_window(&setup, WINDOW, &base.join("window"));
    let mut lock = lock_start_program(&setup, &base.join("lock"), "early_keys");
    let ms = locked_after(&base.join("lock/lock.err"));
    let (_, data) = picture(&setup, &output, &base.join("early.ppm"));
    assert!(all_black(&data), "the output is black after {ms} ms, before the lock screen opens");
    type_text(&setup, PASSWORD);
    let status = setup.command("wtype").args(["-k", "Return"]).status().expect("wtype runs");
    assert!(status.success(), "wtype -k Return ends with {status}");
    let (_, data) = picture(&setup, &output, &base.join("typed.ppm"));
    assert!(all_black(&data), "the output is still black after the typing: the program still runs");
    let status = wait_exit(&mut lock, "the lock does not end after the keys typed before its screen");
    assert!(status.success(), "the lock ends with {status} after the keys typed before its screen");
    wait_for_picture(&setup, &output, &base.join("probe.ppm"), "the window is back after the unlock", red_centre);
    println!("lock: early keys: locked after {ms} ms (1)");
    drop(lock);
    drop(window);
    drop(setup);
    remove_test_dir(&base);
}

/// (2) The program is shown: its colour is on the screen, not the fallback's; a wrong password shows its refusal in a
/// second colour and the lock runs on; the right one leaves with `lock.linger(500ms)`: the leaving colour is seen, the window
/// is hidden during it, and the exit comes 400 to 1500 ms after the Return that granted the check.
#[test]
fn the_program_is_shown_and_its_refusal_and_leaving_are_drawn_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("lock-shown");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let window = start_window(&setup, WINDOW, &base.join("window"));
    let mut lock = lock_start_program(&setup, &base.join("lock"), "shown");
    locked_after(&base.join("lock/lock.err"));
    wait_for_picture(&setup, &output, &base.join("shown.ppm"), "the program's colour is drawn", |width, data| {
        near(pixel(data, width, 5, 5), PROGRAM_GREEN) && red_count(data) == 0
    });

    type_text(&setup, WRONG);
    let status = setup.command("wtype").args(["-k", "Return"]).status().expect("wtype runs");
    assert!(status.success(), "wtype -k Return ends with {status}");
    wait_for_picture(&setup, &output, &base.join("refused.ppm"), "the refusal colour is drawn", |width, data| {
        near(pixel(data, width, 5, 5), PROGRAM_PURPLE)
    });
    assert!(matches!(lock.0.try_wait(), Ok(None)), "the lock still runs after a wrong password");

    type_text(&setup, PASSWORD);
    let sent = Instant::now();
    let status = setup.command("wtype").args(["-k", "Return"]).status().expect("wtype runs");
    assert!(status.success(), "wtype -k Return ends with {status}");
    wait_for_picture(&setup, &output, &base.join("leaving.ppm"), "the leaving colour is drawn", |width, data| {
        near(pixel(data, width, 5, 5), PROGRAM_AMBER) && red_count(data) == 0
    });
    let status = wait_exit(&mut lock, "the lock does not end after the linger");
    let exited = sent.elapsed().as_millis();
    assert!(status.success(), "the lock ends with {status} after the password");
    println!("lock: the program's leaving ends {exited} ms after the Return (2)");
    assert!((400..=1500).contains(&exited), "the lock ends {exited} ms after the Return, not 400 to 1500");
    for file in ["lock.out", "lock.err"] {
        let text = fs::read(base.join("lock").join(file)).expect("the log of the lock is read");
        let text = String::from_utf8_lossy(&text);
        assert!(!text.contains(PASSWORD) && !text.contains(WRONG), "{file} of the lock holds no password");
    }
    wait_for_picture(&setup, &output, &base.join("probe.ppm"), "the window is back after the linger", red_centre);
    drop(window);
    drop(setup);
    remove_test_dir(&base);
}

/// A screen that fades out as a whole while it leaves fades to black: niri draws a red of its own behind a lock surface, which
/// must not be seen through it.
#[test]
fn a_screen_that_fades_out_fades_to_black_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("lock-fading");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let window = start_window(&setup, WINDOW, &base.join("window"));
    let mut lock = lock_start_program(&setup, &base.join("lock"), "fading");
    locked_after(&base.join("lock/lock.err"));
    wait_for_picture(&setup, &output, &base.join("shown.ppm"), "the program's colour is drawn", |width, data| {
        near(pixel(data, width, 5, 5), PROGRAM_GREEN)
    });

    type_text(&setup, PASSWORD);
    let status = setup.command("wtype").args(["-k", "Return"]).status().expect("wtype runs");
    assert!(status.success(), "wtype -k Return ends with {status}");
    // The fade takes 100 ms and the screen stays for 1 s.
    sleep(Duration::from_millis(400));
    let (width, data) = picture(&setup, &output, &base.join("faded.ppm"));
    assert!(matches!(lock.0.try_wait(), Ok(None)), "the picture was taken while the session was locked");
    assert!(all_black(&data), "the faded screen is black, not {:?}", pixel(&data, width, 5, 5));

    let status = wait_exit(&mut lock, "the lock does not end after the linger");
    assert!(status.success(), "the lock ends with {status} after the password");
    wait_for_picture(&setup, &output, &base.join("probe.ppm"), "the window is back after the linger", red_centre);
    drop(window);
    drop(setup);
    remove_test_dir(&base);
}

/// (3) A program with a type error: the fallback is drawn, the diagnostic is on stdout, and the right password unlocks.
#[test]
fn a_program_with_a_type_error_shows_the_fallback_and_the_password_unlocks_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("lock-type-error");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let window = start_window(&setup, WINDOW, &base.join("window"));
    let mut lock = lock_start_program(&setup, &base.join("lock"), "type_error");
    wait_for_picture(&setup, &output, &base.join("probe.ppm"), "the fallback is drawn", |width, data| {
        red_count(data) == 0 && near(pixel(data, width, 5, 5), BACKGROUND)
    });
    // The diagnostic of a program is printed on stdout, as `kachel lock` prints every report (`lock_program_error`).
    let out = fs::read_to_string(base.join("lock/lock.out")).expect("the stdout log of the lock is read");
    assert!(
        out.contains("error[E"),
        "the diagnostic of the program is on stdout: {}",
        tail(&base.join("lock/lock.out"))
    );
    unlock(&setup, &mut lock);
    wait_for_picture(&setup, &output, &base.join("probe.ppm"), "the window is back after the unlock", red_centre);
    drop(window);
    drop(setup);
    remove_test_dir(&base);
}

/// Sends `sig` to `pid`: a lock process that the test started, found below its own `timeout` (`lock_pids`).
fn signal(pid: u32, sig: libc::c_int) {
    // SAFETY: `pid` is a lock process that this test started, found below its own `timeout`, and nothing else is signalled.
    let rc = unsafe { libc::kill(pid as libc::pid_t, sig) };
    assert_eq!(rc, 0, "the signal reaches the lock process {pid}");
}

/// The parent and the child of a lock that the test started: the parent is the process under its `timeout`, the child holds
/// the session (ADR 0117, #309). Both are polled until they exist.
fn lock_pids(lock: &Killed) -> (u32, u32) {
    let deadline = Instant::now() + LIMIT;
    loop {
        if let Some(parent) = child_of(lock.0.id()) {
            if let Some(child) = child_of(parent) {
                return (parent, child);
            }
        }
        assert!(Instant::now() < deadline, "the lock has no parent and child under its timeout");
        sleep(Duration::from_millis(50));
    }
}

/// Whether the process `pid` runs: a zombie, or a process that is gone, does not.
fn alive(pid: u32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| stat.rsplit(')').next().map(|rest| !rest.trim_start().starts_with('Z')))
        .unwrap_or(false)
}

/// Screenshots of `output` until `done` holds for one; every screenshot before it must satisfy `allowed`. Returns how many
/// screenshots were taken. Panics after `LIMIT`, or at the first screenshot that is not `allowed`.
fn picture_until(
    setup: &NestedNiri,
    output: &str,
    file: &Path,
    what: &str,
    done: impl Fn(usize, &[u8]) -> bool,
    allowed: impl Fn(usize, &[u8]) -> bool,
) -> usize {
    let deadline = Instant::now() + LIMIT;
    let mut taken = 0;
    loop {
        let (width, data) = picture(setup, output, file);
        taken += 1;
        if done(width, &data) {
            return taken;
        }
        assert!(allowed(width, &data), "a screenshot {taken} while {what} shows the window or nothing");
        assert!(Instant::now() < deadline, "{what} on the nested niri");
    }
}

/// The window is shown and nothing else: the centre is red and no other picture is drawn over it.
fn window_back(setup: &NestedNiri, output: &str, file: &Path) {
    wait_for_picture(setup, output, file, "the window is back", red_centre);
}

/// (C1): SIGKILL to the child that holds a program lock: the parent starts the built-in fallback in its place, no screenshot in
/// between shows the window, the password unlocks, the exit is 0, and the warning names the signal (ADR 0117, #309).
#[test]
fn a_killed_program_lock_is_replaced_by_the_fallback_and_the_password_unlocks_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("lock-kprog");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let window = start_window(&setup, WINDOW, &base.join("window"));
    let mut lock = lock_start_program(&setup, &base.join("lock"), "shown");
    locked_after(&base.join("lock/lock.err"));
    wait_for_picture(&setup, &output, &base.join("shown.ppm"), "the program's colour is drawn", |width, data| {
        near(pixel(data, width, 5, 5), PROGRAM_GREEN) && red_count(data) == 0
    });
    let (parent, child) = lock_pids(&lock);
    let killed = Instant::now();
    signal(child, libc::SIGKILL);
    let taken = picture_until(
        &setup,
        &output,
        &base.join("frame.ppm"),
        "the fallback replaces the killed program",
        |width, data| red_count(data) == 0 && near(pixel(data, width, 5, 5), BACKGROUND),
        |_, data| red_count(data) == 0,
    );
    println!("lock: kill to fallback {} ms, {taken} screenshots (C1)", killed.elapsed().as_millis());
    let (parent_after, child_after) = lock_pids(&lock);
    assert_eq!(parent_after, parent, "the parent is the same process");
    assert_ne!(child_after, child, "the child is a new process");
    unlock(&setup, &mut lock);
    window_back(&setup, &output, &base.join("probe.ppm"));
    let err = fs::read_to_string(base.join("lock/lock.err")).unwrap_or_default();
    assert!(err.contains("W0030") && err.contains("signal 9"), "the warning names the signal: {err}");
    drop(window);
    drop(setup);
    remove_test_dir(&base);
}

/// (C2): SIGKILL to the parent alone: the child goes on locking, the window stays hidden, and the password unlocks it with
/// the exit of the child (ADR 0117, #309).
#[test]
fn a_killed_parent_leaves_the_child_locking_and_the_password_unlocks_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("lock-ppid");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let window = start_window(&setup, WINDOW, &base.join("window"));
    let lock = lock_start_program(&setup, &base.join("lock"), "shown");
    locked_after(&base.join("lock/lock.err"));
    wait_for_picture(&setup, &output, &base.join("shown.ppm"), "the program's colour is drawn", |width, data| {
        near(pixel(data, width, 5, 5), PROGRAM_GREEN) && red_count(data) == 0
    });
    let (parent, child) = lock_pids(&lock);
    signal(parent, libc::SIGKILL);
    sleep(Duration::from_secs(2));
    assert!(alive(child), "the child goes on after its parent is killed");
    let (width, data) = picture(&setup, &output, &base.join("after-parent.ppm"));
    assert_eq!(red_count(&data), 0, "the window stays hidden while the child locks");
    assert!(!red_centre(width, &data));
    type_text(&setup, PASSWORD);
    let status = setup.command("wtype").args(["-k", "Return"]).status().expect("wtype runs");
    assert!(status.success(), "wtype -k Return ends with {status}");
    let deadline = Instant::now() + LIMIT;
    while alive(child) {
        assert!(Instant::now() < deadline, "the child does not end after the password");
        sleep(Duration::from_millis(50));
    }
    window_back(&setup, &output, &base.join("probe.ppm"));
    drop(lock);
    drop(window);
    drop(setup);
    remove_test_dir(&base);
}

/// (C3): a handler that never returns: after Return the watchdog ends the child within 5 to 12 s, the fallback is drawn, the
/// password unlocks it, and the warning names the reason (ADR 0117, #309).
#[test]
fn a_hanging_handler_is_ended_by_the_watchdog_and_the_password_unlocks_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("lock-hang");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let window = start_window(&setup, WINDOW, &base.join("window"));
    let mut lock = lock_start_program(&setup, &base.join("lock"), "hang");
    locked_after(&base.join("lock/lock.err"));
    wait_for_picture(&setup, &output, &base.join("hang.ppm"), "the program's colour is drawn", |width, data| {
        near(pixel(data, width, 5, 5), PROGRAM_GREEN) && red_count(data) == 0
    });
    type_text(&setup, WRONG);
    let sent = Instant::now();
    let status = setup.command("wtype").args(["-k", "Return"]).status().expect("wtype runs");
    assert!(status.success(), "wtype -k Return ends with {status}");
    picture_until(
        &setup,
        &output,
        &base.join("hang-frame.ppm"),
        "the watchdog ends the hanging handler",
        |width, data| red_count(data) == 0 && near(pixel(data, width, 5, 5), BACKGROUND),
        |_, data| red_count(data) == 0,
    );
    let ms = sent.elapsed().as_millis();
    println!("lock: hang to fallback {ms} ms (C3)");
    assert!((5000..=12000).contains(&ms), "the fallback comes {ms} ms after the Return, not 5 to 12 s");
    unlock(&setup, &mut lock);
    window_back(&setup, &output, &base.join("probe.ppm"));
    let err = fs::read_to_string(base.join("lock/lock.err")).unwrap_or_default();
    assert!(err.contains("it did not answer for 5 s"), "the warning names the reason: {err}");
    drop(window);
    drop(setup);
    remove_test_dir(&base);
}

/// (C4): a program that never opens its screen and stays alive: the outputs are there and nothing is shown, so the watchdog
/// ends it and the fallback is drawn; the password unlocks it (ADR 0117, #309).
#[test]
fn a_program_that_shows_nothing_is_ended_by_the_watchdog_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("lock-silent");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let window = start_window(&setup, WINDOW, &base.join("window"));
    let mut lock = lock_start_program(&setup, &base.join("lock"), "silent");
    locked_after(&base.join("lock/lock.err"));
    wait_for_picture(&setup, &output, &base.join("probe.ppm"), "the fallback is drawn", |width, data| {
        red_count(data) == 0 && near(pixel(data, width, 5, 5), BACKGROUND)
    });
    unlock(&setup, &mut lock);
    window_back(&setup, &output, &base.join("probe.ppm"));
    let err = fs::read_to_string(base.join("lock/lock.err")).unwrap_or_default();
    assert!(err.contains("it showed nothing for 5 s"), "the warning names the reason: {err}");
    drop(window);
    drop(setup);
    remove_test_dir(&base);
}

/// (C5): a content panic and the chord on the real lock. The panic of the content switches to the fallback in place: the child
/// keeps its pid, and no screenshot in between is black or shows the window. The chord Ctrl+Alt+Escape does the same on another
/// program lock (ADR 0117, #309).
#[test]
fn a_content_panic_and_the_chord_switch_in_place_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("lock-panic");
    let setup = NestedNiri::start(&base);
    let output = the_output(&setup);
    let window = start_window(&setup, WINDOW, &base.join("window"));

    let mut panicking = lock_start_program(&setup, &base.join("panic"), "content_panic");
    locked_after(&base.join("panic/lock.err"));
    wait_for_picture(&setup, &output, &base.join("panic-shown.ppm"), "the program's colour is drawn", |width, data| {
        near(pixel(data, width, 5, 5), PROGRAM_GREEN) && red_count(data) == 0
    });
    let (_, child) = lock_pids(&panicking);
    type_text(&setup, "boom");
    picture_until(
        &setup,
        &output,
        &base.join("panic-frame.ppm"),
        "the content panics",
        |width, data| red_count(data) == 0 && near(pixel(data, width, 5, 5), BACKGROUND),
        |_, data| red_count(data) == 0 && !all_black(data),
    );
    let (_, child_after) = lock_pids(&panicking);
    assert_eq!(child_after, child, "the panic switches in place: the child keeps its pid");
    unlock(&setup, &mut panicking);
    window_back(&setup, &output, &base.join("probe.ppm"));
    let err = fs::read_to_string(base.join("panic/lock.err")).unwrap_or_default();
    assert!(err.contains("panicked"), "the warning names the panic: {err}");

    let mut chord = lock_start_program(&setup, &base.join("chord"), "shown");
    locked_after(&base.join("chord/lock.err"));
    wait_for_picture(&setup, &output, &base.join("chord-shown.ppm"), "the program's colour is drawn", |width, data| {
        near(pixel(data, width, 5, 5), PROGRAM_GREEN) && red_count(data) == 0
    });
    let (_, child) = lock_pids(&chord);
    let status = setup
        .command("wtype")
        .args(["-M", "ctrl", "-M", "alt", "-k", "Escape", "-m", "alt", "-m", "ctrl"])
        .status()
        .expect("wtype runs");
    assert!(status.success(), "the chord is typed: {status}");
    picture_until(
        &setup,
        &output,
        &base.join("chord-frame.ppm"),
        "the chord switches to the fallback",
        |width, data| red_count(data) == 0 && near(pixel(data, width, 5, 5), BACKGROUND),
        |_, data| red_count(data) == 0 && !all_black(data),
    );
    let (_, child_after) = lock_pids(&chord);
    assert_eq!(child_after, child, "the chord switches in place: the child keeps its pid");
    unlock(&setup, &mut chord);
    window_back(&setup, &output, &base.join("probe.ppm"));
    let err = fs::read_to_string(base.join("chord/lock.err")).unwrap_or_default();
    assert!(err.contains("Ctrl+Alt+Escape was pressed"), "the warning names the chord: {err}");
    drop(window);
    drop(setup);
    remove_test_dir(&base);
}

/// The path of the session that the stand-in of logind names (`GetSession`), and the bar's copy in the test directory.
const SESSION: &str = "/org/freedesktop/login1/session/_32";
/// The sample bar, which the test runs as a copy (its `lock/` has the lock program; the symlinks of the copy are kept).
const BAR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/bar");

/// What the bar's session package (#310) sees of the stand-in of logind: the times it asked for the session, and each value
/// of `SetLockedHint` (the lock sends them). The stand-in owns `org.freedesktop.login1` on the test's bus.
struct Session {
    asked: mpsc::Receiver<()>,
    hints: mpsc::Receiver<bool>,
}

/// The stand-in of logind on the bus at `address` for the bar's session: `GetSession` answers `SESSION`, the property
/// `LockedHint` is the last hint, and the method `TestLock` (called by the test) sends the `Lock` signal of the session from
/// the owner of the name, as logind does. It is ready when this returns.
fn start_session(address: &str) -> Session {
    let address = address.to_string();
    let (asked_tx, asked) = mpsc::channel();
    let (hints_tx, hints) = mpsc::channel();
    let (ready, started) = mpsc::channel();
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
            let mut locked = false;
            let mut stream = MessageStream::from(&connection);
            while let Some(message) = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await {
                let Ok(message) = message else { return };
                if message.message_type() != zbus::message::Type::MethodCall {
                    continue;
                }
                let header = message.header();
                let member = header.member().map(|m| m.as_str().to_string()).unwrap_or_default();
                match member.as_str() {
                    "GetSession" => {
                        asked_tx.send(()).expect("the test listens");
                        let path = zbus::ObjectPath::try_from(SESSION).expect("the path is valid");
                        connection.reply(&header, &path).await.expect("the answer is sent");
                    }
                    "TestLock" => {
                        connection
                            .emit_signal(None::<()>, SESSION, "org.freedesktop.login1.Session", "Lock", &())
                            .await
                            .expect("the signal is sent");
                        connection.reply(&header, &()).await.expect("the answer is sent");
                    }
                    "Get" => {
                        // The property `LockedHint` of the session is the only one that is read here.
                        connection
                            .reply(&header, &zbus::zvariant::Value::from(locked))
                            .await
                            .expect("the answer is sent");
                    }
                    "SetLockedHint" => {
                        let (value,): (bool,) = message.body().deserialize().expect("the argument is read");
                        locked = value;
                        hints_tx.send(value).expect("the test listens");
                        connection.reply(&header, &()).await.expect("the answer is sent");
                    }
                    _ => {}
                }
            }
        });
    });
    started.recv_timeout(Duration::from_secs(2)).expect("the stand-in is ready within 2 s");
    Session { asked, hints }
}

/// Calls `TestLock` of the stand-in on the bus at `address`: the stand-in sends the `Lock` signal of the session.
fn send_lock_signal(address: &str) {
    let address = address.to_string();
    zbus::block_on(async move {
        let connection =
            zbus::connection::Builder::address(address.as_str()).build().await.expect("the test connects to the bus");
        connection
            .call_method(
                Some("org.freedesktop.login1"),
                "/org/freedesktop/login1",
                Some("org.freedesktop.login1.Manager"),
                "TestLock",
                &(),
            )
            .await
            .expect("the stand-in sends the signal");
    });
}

/// The pid of the niri of the setup: the process `niri` whose environment has the runtime directory of the setup.
fn niri_pid(setup: &NestedNiri) -> u32 {
    let run = format!("XDG_RUNTIME_DIR={}", setup.dir.join("run").display());
    for entry in fs::read_dir("/proc").expect("/proc is read") {
        let Ok(entry) = entry else { continue };
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else { continue };
        let comm = fs::read_to_string(entry.path().join("comm")).unwrap_or_default();
        if comm.trim() != "niri" {
            continue;
        }
        let environ = fs::read(entry.path().join("environ")).unwrap_or_default();
        if environ.split(|byte| *byte == 0).any(|var| var == run.as_bytes()) {
            return pid;
        }
    }
    panic!("the niri of the setup is not running");
}

/// The variables of niri's environment: both buses are the test's, and the runtime and the XDG directories are below the test
/// directory, so a lock that niri starts reads the bus of the test and writes nothing outside it (#310).
fn assert_niri_environment(setup: &NestedNiri, base: &Path, system: &str) {
    let pid = niri_pid(setup);
    let environ = fs::read(format!("/proc/{pid}/environ")).expect("the environment of niri is read");
    let vars: Vec<String> = environ.split(|byte| *byte == 0).map(|v| String::from_utf8_lossy(v).into_owned()).collect();
    let value = |name: &str| {
        vars.iter()
            .find_map(|var| var.strip_prefix(&format!("{name}=")))
            .unwrap_or_else(|| panic!("niri has no {name}"))
            .to_string()
    };
    assert_eq!(value("DBUS_SYSTEM_BUS_ADDRESS"), system, "niri gets the bus of the test");
    let below = |path: &str| path.starts_with(&base.display().to_string());
    assert!(
        below(&value("DBUS_SESSION_BUS_ADDRESS").trim_start_matches("unix:path=")),
        "the session bus is below the test"
    );
    assert!(below(&value("XDG_RUNTIME_DIR")), "the runtime directory is below the test");
    assert!(below(&value("XDG_STATE_HOME")), "the state directory is below the test");
    assert!(below(&value("XDG_CONFIG_HOME")), "the config directory is below the test");
    assert!(below(&value("HOME")), "the home directory is below the test");
}

/// Starts the bar copy in `bar` on the setup: `kachel-lock-test run` with its inspector on `socket`, and the system bus of the
/// test. The process is killed by its guard.
fn start_bar(setup: &NestedNiri, system: &str, bar: &Path, socket: &Path, dir: &Path) -> Killed {
    fs::create_dir_all(dir).expect("the directory of the bar's log is created");
    let child = lock_command_for_run(setup)
        .arg("run")
        .arg("--inspect-socket")
        .arg(socket)
        .arg("bar")
        .current_dir(bar.parent().expect("the bar is in the test directory"))
        .env("DBUS_SYSTEM_BUS_ADDRESS", system)
        .stdout(Stdio::from(File::create(dir.join("bar.out")).expect("the log is created")))
        .stderr(Stdio::from(File::create(dir.join("bar.err")).expect("the log is created")))
        .spawn()
        .expect("the bar starts");
    Killed(child)
}

/// The command of `kachel-lock-test` on the setup, for its ordinary command line (`run`, `inspect`, `call`).
fn lock_command_for_run(setup: &NestedNiri) -> Command {
    setup.command(LOCK)
}

/// Waits until the inspector of the bar answers `wait` (the shell is idle), at most `LIMIT`.
fn wait_for_bar(setup: &NestedNiri, socket: &Path) {
    let deadline = Instant::now() + LIMIT;
    loop {
        if socket.exists() {
            let status = lock_command_for_run(setup)
                .args(["inspect", "--socket"])
                .arg(socket)
                .args(["--json", "wait"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if status.is_ok_and(|s| s.success()) {
                return;
            }
        }
        assert!(Instant::now() < deadline, "the bar's inspector does not answer within {LIMIT:?}");
        sleep(Duration::from_millis(200));
    }
}

/// Copies the sample bar to `to` with `cp -a`, so that the symlinks of its `lock/` are kept.
fn copy_bar(to: &Path) {
    let _ = fs::remove_dir_all(to);
    let status = Command::new("cp").arg("-a").arg(BAR).arg(to).status().expect("cp runs");
    assert!(status.success(), "the copy of the bar ends with {status}");
    let link = fs::read_link(to.join("lock/theme")).expect("the lock program keeps its theme link");
    assert_eq!(link, Path::new("../theme"), "the link is relative in the copy");
}

/// (h): the bar's session (#310) on a nested niri. `call session lock` locks the session through `lock.start`; the bar is
/// killed while the lock holds, and the lock stays; the password unlocks, and the window comes back. A `Lock` signal of the
/// session (the stand-in of logind) locks the same way, after the bar is started again.
#[test]
fn the_bar_session_locks_by_call_and_by_signal_and_the_lock_outlives_the_bar_on_a_nested_niri() {
    if !tools_present() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let base = test_dir("bar-session");
    // The setup is the test directory (its socket paths are short), so the bus is started after it: its address is known now.
    let address = format!("unix:path={}", base.join("sysbus/bus").display());
    let setup = NestedNiri::start_on_system_bus(&base, &address);
    let bus = SystemBus::start(&base.join("sysbus"));
    assert_eq!(bus.address, address, "the bus listens where niri was told");
    assert_niri_environment(&setup, &base, &bus.address);
    let output = the_output(&setup);
    let window = start_window(&setup, WINDOW, &base.join("window"));
    let session = start_session(&bus.address);
    let bar = base.join("bar");
    copy_bar(&bar);
    let probe = base.join("probe.ppm");

    // Round 1: the call. The bar asks logind for its session; `call session lock` locks, and the hint says so.
    let socket = base.join("bar-1.sock");
    let mut shell = start_bar(&setup, &bus.address, &bar, &socket, &base.join("bar-1"));
    session.asked.recv_timeout(LIMIT).expect("the bar asks logind for its session");
    wait_for_bar(&setup, &socket);
    let started = Instant::now();
    let answer = lock_command_for_run(&setup)
        .args(["call", "--socket"])
        .arg(&socket)
        .args(["session", "lock"])
        .output()
        .expect("kachel-lock-test call runs");
    assert!(answer.status.success(), "the call of session lock ends with {}", answer.status);
    let locked = session.hints.recv_timeout(LIMIT).expect("the hint says locked after the call");
    assert!(locked, "the first hint of the call is `true`");
    println!("bar-session: locked {} ms after the call", started.elapsed().as_millis());
    wait_for_picture(&setup, &output, &probe, "the bar's lock is drawn", |width, data| {
        red_count(data) == 0 && !near(pixel(data, width, 5, 5), BACKGROUND)
    });

    // The bar is killed (SIGKILL): the lock is still there, and no hint is sent.
    shell.0.kill().expect("the bar is killed");
    let _ = shell.0.wait();
    sleep(Duration::from_secs(1));
    let (width, data) = picture(&setup, &output, &probe);
    assert_eq!(red_count(&data), 0, "the window stays hidden after the bar is killed");
    assert!(!near(pixel(&data, width, 5, 5), BACKGROUND), "the bar's lock screen stays after the bar is killed");
    if let Ok(value) = session.hints.try_recv() {
        panic!("a hint {value} arrived after the locked one, while the bar was killed");
    }

    // The password unlocks: the hint is false, and the window is back.
    type_text(&setup, PASSWORD);
    let status = setup.command("wtype").args(["-k", "Return"]).status().expect("wtype runs");
    assert!(status.success(), "wtype -k Return ends with {status}");
    let unlocked = session.hints.recv_timeout(Duration::from_secs(5)).expect("the hint is false after the unlock");
    assert!(!unlocked, "the second hint is `false`");
    wait_for_picture(&setup, &output, &probe, "the window is back after the unlock", |width, data| {
        red_centre(width, data)
    });

    // Round 2: the signal. The bar starts again; the `Lock` of the session locks, and the password unlocks again.
    let socket = base.join("bar-2.sock");
    let shell = start_bar(&setup, &bus.address, &bar, &socket, &base.join("bar-2"));
    session.asked.recv_timeout(LIMIT).expect("the second bar asks logind for its session");
    wait_for_bar(&setup, &socket);
    send_lock_signal(&bus.address);
    let locked = session.hints.recv_timeout(LIMIT).expect("the hint says locked after the signal");
    assert!(locked, "the hint of the signal is `true`");
    wait_for_picture(&setup, &output, &probe, "the bar's lock is drawn after the signal", |width, data| {
        red_count(data) == 0 && !near(pixel(data, width, 5, 5), BACKGROUND)
    });
    type_text(&setup, PASSWORD);
    let status = setup.command("wtype").args(["-k", "Return"]).status().expect("wtype runs");
    assert!(status.success(), "wtype -k Return ends with {status}");
    let unlocked =
        session.hints.recv_timeout(Duration::from_secs(5)).expect("the hint is false after the second unlock");
    assert!(!unlocked, "the hint after the second unlock is `false`");
    wait_for_picture(&setup, &output, &probe, "the window is back after the second unlock", |width, data| {
        red_centre(width, data)
    });
    drop(shell);
    drop(window);
    drop(setup);
    remove_test_dir(&base);
}
