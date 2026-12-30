//! The session lock on a nested niri (ADR 0117, #307): `kachel-lock-test`, which checks the password `lock-test-7` with a fake
//! checker, locks the nested niri that the test started, and must hide the window of `kachel-lock-window`. Every lock starts
//! through `lock_command` on the setup of the test, and no test calls PAM or types a password to the released `kachel lock`.

#[path = "../../kachel-cli/tests/common/nested.rs"]
#[allow(dead_code)]
mod nested;

use std::fs::{self, File};
use std::path::Path;
use std::process::Stdio;
use std::thread::sleep;
use std::time::{Duration, Instant};

use nested::*;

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
    fs::create_dir_all(dir).expect("the directory of the lock is created");
    let child = lock_command(setup, LOCK)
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
