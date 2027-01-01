//! The clock follows the zone of the system (ADR 0025, amended for M17, #338). A run with a real clock whose program uses
//! `time.format` reads the zone that `/etc/localtime` names by its links (`KACHEL_LOCALTIME` is the stand-in for the file
//! here), follows a change of the file while it runs, and keeps the zone of `TZ` when `TZ` is set. The program prints the
//! zone of a Time that is a `state`, so that the text must be shown again when the zone changes. The tests wait for the
//! printed lines, not for fixed times.

mod common;

use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use common::{WithBackend, PROGRAM_BACKENDS};

/// Prints the zone and its offset of a Time taken at the start of the run, every 50 ms.
/// `shell.on_change` reads the zone's offset, and the seconds since the epoch, which are the same in every zone.
const PROGRAM: &str = r#"import "kachel/shell"
import "std/time"

-- A Time kept in a state: its text is a binding, so a change of the zone must reach it (ADR 0025).
state moment = time.current()
derived text = time.format(moment, "%Z %z")

fn report()
  print(text)
  time.after(50ms, fn() report() end)
end

pub fn main()
  shell.on_change(fn() time.format(moment, "%z") end, fn(z) print("changed {z}") end)
  shell.on_change(fn() time.format(moment, "%s") end, fn(_) print("instant changed") end)
  report()
end
"#;

/// A `kachel run` of the program, whose lines are read by a thread.
struct Run {
    child: Child,
    lines: Receiver<String>,
}

impl Run {
    /// Starts the program in `dir`. The zone file is `dir/localtime`; `TZ` is set to `tz` when it is given, and is removed
    /// otherwise (the harness of the tests sets it to UTC).
    fn start(dir: &Path, backend: &str, tz: Option<&str>) -> Run {
        let mut command = common::kachel();
        command
            .args(["run", "main.kl"])
            .with_backend(backend)
            .current_dir(dir)
            .env("KACHEL_LOCALTIME", dir.join("localtime"))
            .env_remove("TZ")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(tz) = tz {
            command.env("TZ", tz);
        }
        let mut child = command.spawn().expect("kachel runs");
        let stdout = child.stdout.take().expect("the stdout is piped");
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    return;
                }
            }
        });
        Run { child, lines }
    }

    /// Reads lines until one is `want`, and returns the lines read; the test fails after 20 s.
    fn until(&self, want: &str) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut seen = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = self
                .lines
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("the line {want:?} did not come; the lines were {seen:?}"));
            let done = line == want;
            seen.push(line);
            if done {
                return seen;
            }
        }
    }

    /// Reads `count` lines, which must all be `want`.
    fn only(&self, want: &str, count: usize) {
        for _ in 0..count {
            let line = self.lines.recv_timeout(Duration::from_secs(20)).expect("a line is printed");
            assert_eq!(line, want, "the zone does not change");
        }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A directory of one test, with the program and the zone files of the system: `zoneinfo/<zone>` for each zone.
fn project(name: &str, backend: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("clock_zone_{name}_{backend}"));
    let _ = fs::remove_dir_all(&dir);
    for zone in ["Asia/Tokyo", "Asia/Kolkata", "Europe/Berlin"] {
        let file = dir.join("zoneinfo").join(zone);
        fs::create_dir_all(file.parent().expect("a directory")).expect("a directory");
        fs::write(&file, b"TZif").expect("a zone file");
    }
    fs::write(dir.join("main.kl"), PROGRAM).expect("the program is written");
    dir
}

/// Points `dir/localtime` at the zone `zone`, by a new link renamed over the old one (as a package update does).
fn point_to(dir: &Path, zone: &str) {
    let next = dir.join("localtime.next");
    let _ = fs::remove_file(&next);
    symlink(dir.join("zoneinfo").join(zone), &next).expect("a link is made");
    fs::rename(&next, dir.join("localtime")).expect("the link is replaced");
}

#[test]
fn the_clock_follows_the_zone_of_the_system() {
    for backend in PROGRAM_BACKENDS {
        let dir = project("follow", backend);
        point_to(&dir, "Asia/Tokyo");
        let run = Run::start(&dir, backend, None);
        run.until("JST +0900");

        // The handler of a value that changes runs; the one of a value that stays the same does not.
        point_to(&dir, "Asia/Kolkata");
        let mut seen = run.until("changed +0530");
        seen.extend(run.until("IST +0530"));

        fs::remove_file(dir.join("localtime")).expect("the link is removed");
        seen.extend(run.until("UTC +0000"));

        point_to(&dir, "Asia/Tokyo");
        seen.extend(run.until("JST +0900"));
        assert!(
            !seen.iter().any(|line| line == "instant changed"),
            "a value that stays the same calls no handler: {seen:?}"
        );
    }
}

#[test]
fn a_zone_that_is_set_in_tz_comes_first() {
    for backend in PROGRAM_BACKENDS {
        let dir = project("tz", backend);
        point_to(&dir, "Asia/Kolkata");
        let run = Run::start(&dir, backend, Some("Asia/Tokyo"));
        run.until("JST +0900");

        point_to(&dir, "Europe/Berlin");
        run.only("JST +0900", 5);
    }
}
