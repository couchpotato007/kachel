//! The large tail-call cases of M3-10 (issue #60, acceptance): a tail-recursive countdown of 10 000 000 and mutual tail
//! recursion of depth 1 000 000 run on both backends without E0506. They are ignored in the debug test build, because the
//! interpreter needs about 100 s for the countdown there. Run them with `cargo test --release -p kachel-cli --test
//! tail_calls_large -- --ignored`. The depth-100 000 versions of the same programs are golden cases in `tests/golden/run`.

use std::fs;
use std::process::Command;

fn run_on(backend: &str, name: &str, program: &str) -> String {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("tail_calls_large");
    fs::create_dir_all(&dir).expect("the test directory can be created");
    fs::write(dir.join(format!("{name}.kl")), program).expect("the program can be written");
    let output = Command::new(env!("CARGO_BIN_EXE_kachel"))
        .args(["run", &format!("--backend={backend}"), &format!("{name}.kl")])
        .env_remove("NIRI_SOCKET")
        .env_remove("WAYLAND_DISPLAY")
        .current_dir(&dir)
        .output()
        .expect("kachel runs");
    assert!(
        output.status.success(),
        "{name} on {backend} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

const COUNTDOWN: &str = "fn countdown(n: int): int\n  if n == 0 then 0 else countdown(n - 1) end\nend\n\npub fn main()\n  print(countdown(10000000))\nend\n";

const PARITY: &str = "fn is_even(n: int): bool\n  if n == 0 then true else is_odd(n - 1) end\nend\n\nfn is_odd(n: int): bool\n  if n == 0 then false else is_even(n - 1) end\nend\n\npub fn main()\n  print(is_even(1000000))\n  print(is_odd(1000000))\nend\n";

#[test]
#[ignore = "large: run with --release -- --ignored"]
fn countdown_of_ten_million_runs_on_both_backends() {
    assert_eq!(run_on("interp", "countdown", COUNTDOWN), "0\n");
    assert_eq!(run_on("jit", "countdown", COUNTDOWN), "0\n");
}

#[test]
#[ignore = "large: run with --release -- --ignored"]
fn mutual_tail_recursion_of_depth_one_million_runs_on_both_backends() {
    assert_eq!(run_on("interp", "parity", PARITY), "true\nfalse\n");
    assert_eq!(run_on("jit", "parity", PARITY), "true\nfalse\n");
}
