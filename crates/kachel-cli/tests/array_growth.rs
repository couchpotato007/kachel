//! Building an array with `xs = append(xs, i)` in a loop stays linear (ADR 0036, "Interpreter (M3-08)", G4): an unshared
//! array grows in place, so 100 000 appends take far less than a copy per append would (about 5 * 10^9 element copies).

use std::fs;
use std::process::Command;
use std::time::{Duration, Instant};

#[test]
fn a_loop_of_appends_builds_the_array_in_linear_time() {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("array_growth");
    fs::create_dir_all(&dir).expect("the test directory can be created");
    let program = "pub fn main()\n  var xs = []\n  var i = 0\n  while i < 100000 do\n    xs = append(xs, i)\n    i = i + 1\n  end\n  print(len(xs))\n  print(xs[99999])\nend\n";
    fs::write(dir.join("main.kl"), program).expect("the program can be written");

    let started = Instant::now();
    let output = Command::new(env!("CARGO_BIN_EXE_kachel"))
        .args(["run", "main.kl"])
        .env_remove("NIRI_SOCKET")
        .env_remove("WAYLAND_DISPLAY")
        .current_dir(&dir)
        .output()
        .expect("kachel runs");
    let elapsed = started.elapsed();

    assert!(output.status.success(), "kachel failed: {}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "100000\n99999\n");
    assert!(elapsed < Duration::from_secs(2), "100 000 appends took {elapsed:?}");
}
