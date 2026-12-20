//! The aarch64 cross check (ADR 0059, point 3): a program with a tail call, a closure, a float operation, a string concat
//! and an array push lowers for aarch64 without error. Nothing is linked or run.

use crate::lower::{cross_check, global_layout, roots_of};
use kachel_ir::{lower as lower_program, monomorphize};
use kachel_sema::{analyze, Arg};

/// Parses and monomorphizes `source` (a `main.kl`), as the source tests do.
fn mono_of(name: &str, source: &str) -> kachel_ir::MonoProgram {
    let dir = std::env::temp_dir().join(format!("kachel-jit-cross-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let path = dir.join("main.kl");
    std::fs::write(&path, source).expect("the program can be written");
    let analysis = analyze(&[Arg {
        display: "main.kl".into(),
        path,
    }])
    .expect("the program can be read");
    assert!(
        analysis.diagnostics.is_empty(),
        "the program has diagnostics: {:?}",
        analysis.diagnostics.first().map(|d| d.message.clone())
    );
    let program = lower_program(&analysis);
    let main = program.main.expect("the program has a main");
    let mono = monomorphize(&program, &[main]);
    let _ = std::fs::remove_dir_all(&dir);
    mono
}

#[test]
fn a_program_with_tail_calls_closures_floats_strings_and_arrays_lowers_for_aarch64() {
    let source = "\
fn count(n: int, acc: int): int
  if n == 0 then
    return acc
  end
  count(n - 1, acc + 1)
end

pub fn main()
  let add = fn(x: int) x + count(2, 0) end
  let half = 1.5 * 2.0
  var words = []
  words = append(words, \"a\" .. \"b\")
  print(add(1))
  print(half)
  print(len(words))
end
";
    let mono = mono_of("aarch64", source);
    let globals = global_layout(&mono).expect("the globals have a layout");
    let roots = roots_of(&mono);
    assert_eq!(cross_check(&mono, &roots, &globals, false), Ok(()));
    assert_eq!(cross_check(&mono, &roots, &globals, true), Ok(()));
}
