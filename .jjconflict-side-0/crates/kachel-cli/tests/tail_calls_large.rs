//! The large tail-call cases of M3-10 (issue #60, acceptance): a tail-recursive countdown of 10 000 000 and mutual tail
//! recursion of depth 1 000 000 run on both backends without E0506. They are ignored in the debug test build, because the
//! interpreter needs about 100 s for the countdown there. Run them with `cargo test --release -p kachel-cli --test
//! tail_calls_large -- --ignored`. The depth-100 000 versions of the same programs are golden cases in `tests/golden/run`.
mod common;

use std::fs;
use std::process::Command;

fn run_on(backend: &str, name: &str, program: &str) -> String {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("tail_calls_large");
    fs::create_dir_all(&dir).expect("the test directory can be created");
    fs::write(dir.join(format!("{name}.kl")), program).expect("the program can be written");
    let output = Command::new(env!("CARGO_BIN_EXE_kachel"))
        .env("VK_ICD_FILENAMES", common::lavapipe_icd())
        .args(["run", &format!("--backend={backend}"), &format!("{name}.kl")])
        .env_remove("NIRI_SOCKET")
        .env_remove("WAYLAND_DISPLAY")
        .current_dir(&dir)
        .output()
        .expect("kachel runs");
    assert!(output.status.success(), "{name} on {backend} failed: {}", String::from_utf8_lossy(&output.stderr));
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

/// Mutual recursion where `odd` passes a local it owns (a string made in its frame) to `even`: `even`'s parameter is owned
/// by the component (ADR 0054, point 4), so the tail calls stay tail calls at depth 10 000 000 (no call that keeps a
/// frame). `odd` does not read its own parameter, so nothing else makes `even`'s parameter owned.
const OWNED_PARITY: &str = "fn even(n: int, s: string): int\n  if n == 0 then 1 else odd(n - 1, s) end\nend\n\nfn odd(n: int, s: string): int\n  let t = \"x\"\n  if n == 0 then 0 else even(n - 1, t) end\nend\n\npub fn main()\n  print(even(10000000, \"x\"))\n  print(odd(10000000, \"x\"))\nend\n";

#[test]
#[ignore = "large: run with --release -- --ignored"]
fn mutual_tail_recursion_with_an_owned_argument_of_depth_ten_million_runs_on_both_backends() {
    assert_eq!(run_on("interp", "owned_parity", OWNED_PARITY), "1\n0\n");
    assert_eq!(run_on("jit", "owned_parity", OWNED_PARITY), "1\n0\n");
}

/// A borrowing function used as a value (ADR 0054, 67-C point 4; 67-D point 1): `count` only reads its string parameter,
/// so it borrows it, and it is passed on as a function value. Each step tail-calls `apply`, which tail-calls the value.
/// The value's entry keeps the tail call, so the depth is 10 000 000 on both backends.
const ITEM_BORROW: &str = "fn size(s: string): int\n  if s == \"a\" then 1 else 2 end\nend\n\nfn count(n: int, s: string): int\n  if n == 0 then size(s) else apply(count, n - 1, \"b\") end\nend\n\nfn apply(f: fn(int, string) -> int, n: int, t: string): int\n  f(n, t)\nend\n\npub fn main()\n  print(count(10000000, \"a\"))\nend\n";

#[test]
#[ignore = "large: run with --release -- --ignored"]
fn recursion_through_a_borrowing_function_value_of_depth_ten_million_runs_on_both_backends() {
    assert_eq!(run_on("interp", "item_borrow", ITEM_BORROW), "2\n");
    assert_eq!(run_on("jit", "item_borrow", ITEM_BORROW), "2\n");
}

/// The same recursion at depth 60 000 000 on the JIT only. The depth of 10 000 000 fits the program stack even when each
/// step keeps a frame (the wrapper's frame is small), so this depth is the one that tells a tail call from a kept frame.
#[test]
#[ignore = "large: run with --release -- --ignored"]
fn recursion_through_a_borrowing_function_value_of_depth_sixty_million_runs_on_the_jit() {
    let program = ITEM_BORROW.replace("10000000", "60000000");
    assert_eq!(run_on("jit", "item_borrow_60m", &program), "2\n");
}
