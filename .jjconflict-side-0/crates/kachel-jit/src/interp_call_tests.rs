//! A call of a dynamic function from compiled code (ADR 0050, Amendment): the interpreter runs the function, and the session on
//! the JIT gives the interpreter's results and panics, with the same frames. The objects the calls make are given back on
//! the thread of the session (`live_objects` counts per thread), also through a panic.

use crate::{Compiled, JitEvaluator};
use kachel_ir::{lower, monomorphize, owned_int, Clock, FnId, Owned, Panic, Program, Runtime, Session, ROOT_OWNER};
use kachel_rt::{live_objects, value_ops};
use kachel_sema::{analyze, Arg};

/// `sum_or_show` and `boom` are polymorphic recursions whose types grow, so they are dynamic (ADR 0050). Their entries
/// `quiet` and `loud` are monomorphic and call them.
const SOURCE: &str = r#"fn sum_or_show(n: int, x: a): string
  let made = {v = x, names = ["a{n}", "b"]}
  if n == 0 then show(x) else sum_or_show(n - 1, (x, made.names)) end
end

fn boom(n: int, x: a): string
  let made = [x, x]
  if n == 0 then panic("bottom {len(made)}") else boom(n - 1, (x, made)) end
end

pub fn quiet(n: int): string
  sum_or_show(n, "s")
end

pub fn loud(n: int): string
  boom(n, "s")
end

pub fn main()
  print(quiet(1))
end
"#;

/// Compiles `source` (a `main.kl` of the program) without running it.
fn compile(name: &str, source: &str) -> Program {
    let dir = std::env::temp_dir().join(format!("kachel-jit-interp-call-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let path = dir.join("main.kl");
    std::fs::write(&path, source).expect("the program can be written");
    let analysis = analyze(&[Arg { display: "main.kl".into(), path }]).expect("the program can be read");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        analysis.diagnostics.is_empty(),
        "the program has diagnostics: {:?}",
        analysis.diagnostics.first().map(|d| d.message.clone())
    );
    lower(&analysis)
}

fn index(program: &Program, name: &str) -> FnId {
    program
        .functions
        .iter()
        .position(|f| f.name == name)
        .unwrap_or_else(|| panic!("the program has no function `{name}`"))
}

/// What one call of the script returned: the value as `show` gives it, or the panic.
#[derive(Debug, PartialEq)]
enum Step {
    Value(String),
    Panic(Panic),
}

fn step(result: Result<Owned, Panic>) -> Step {
    match result {
        Ok(owned) => Step::Value(value_ops::show(owned.info().ty(), owned.words())),
        Err(panic) => Step::Panic(panic),
    }
}

/// The calls of the script: `quiet` at depth 0 and 3, then `loud` at depth 0 and 2.
fn script(session: &mut Session<'_>, program: &Program) -> Vec<Step> {
    let quiet = index(program, "quiet");
    let loud = index(program, "loud");
    let mut steps = Vec::new();
    for (func, n) in [(quiet, 0), (quiet, 3), (loud, 0), (loud, 2)] {
        steps.push(step(session.call(ROOT_OWNER, func, vec![owned_int(n)])));
    }
    steps
}

#[test]
fn a_dynamic_function_on_the_interpreter_gives_its_results_and_panics_and_leaves_no_object() {
    let program = compile("results", SOURCE);
    let entries: Vec<FnId> = ["quiet", "loud"].iter().map(|name| index(&program, name)).collect();
    let before = live_objects();

    let mut interp_out: Vec<u8> = Vec::new();
    let interp_steps = {
        let mut runtime = Runtime::new(&program, &mut interp_out, Clock::Real).expect("the initializers run");
        script(runtime.session(), &program)
    };

    let mut jit_out: Vec<u8> = Vec::new();
    let mono = monomorphize(&program, &entries);
    assert!(mono.polymorphic_recursion.is_some(), "the program has a dynamic function");
    let compiled = Compiled::compile_session(&mono).expect("the program compiles");
    let jit_steps = {
        let mut runtime = Runtime::with_evaluator(&program, Clock::Real, None, |state| {
            Box::new(JitEvaluator::new(compiled, &program, &mut jit_out, state))
        })
        .expect("the initializers run");
        script(runtime.session(), &program)
    };

    assert!(matches!(&jit_steps[0], Step::Value(text) if text == "s"), "quiet returns \"s\": {:?}", jit_steps[0]);
    assert!(
        matches!(&jit_steps[2], Step::Panic(p) if p.code == "E0505" && p.message == "bottom 2"),
        "loud panics: {:?}",
        jit_steps[2]
    );
    assert_eq!(jit_steps, interp_steps, "the JIT gives the interpreter's results and panics, frames included");
    assert_eq!(jit_out, interp_out, "the output of the calls is the same");
    assert_eq!(live_objects(), before, "the calls leave no object alive on the session's thread");
}
