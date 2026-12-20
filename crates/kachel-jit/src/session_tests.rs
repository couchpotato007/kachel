//! A session on the JIT (ADR 0049): a program without UI constructs gives the same results in a session on the JIT as in a
//! session on the interpreter. The session calls function instances with arguments, closure objects and thunks, and its
//! top-level lets are set once, when it starts. A panic comes back as the same `Panic` on both.

use crate::{Compiled, JitEvaluator};
use kachel_diag::{span_of, Span};
use kachel_ir::{lower, monomorphize, owned_int, Clock, FnId, Owned, Panic, Program, Runtime, Session, ROOT_OWNER};
use kachel_rt::{live_objects, value_ops};
use kachel_sema::{analyze, Arg};

const SOURCE: &str = "\
let greeting = announce()

fn announce(): int
  print(\"init\")
  1000
end

pub fn add(a: int, b: int): int
  a + b
end

pub fn make_adder(n: int)
  fn(x) x + n end
end

pub fn make_thunk(n: int)
  fn() n * n end
end

pub fn make_picker()
  fn(i) [10, 20][i] end
end

pub fn pick(i: int): int
  [10, 20][i]
end

pub fn main()
  print(greeting)
end
";

/// Compiles `source` (a `main.kl` of the program) without running it.
fn compile(name: &str, source: &str) -> Program {
    let dir = std::env::temp_dir().join(format!("kachel-jit-session-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let path = dir.join("main.kl");
    std::fs::write(&path, source).expect("the program can be written");
    let analysis = analyze(&[Arg { display: "main.kl".into(), path }]).expect("the program can be read");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(analysis.diagnostics.is_empty(), "the program has diagnostics: {:?}", analysis.diagnostics.first().map(|d| d.message.clone()));
    lower(&analysis)
}

fn index(program: &Program, name: &str) -> FnId {
    program.functions.iter().position(|f| f.name == name).unwrap_or_else(|| panic!("the program has no function `{name}`"))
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

/// The calls a session makes: function instances with arguments, closure objects made by a function, thunks, a panic in
/// a function and in a closure, and a call after the panics (the session still works).
fn script(session: &mut Session, program: &Program) -> Vec<Step> {
    let span: Span = span_of("", 0..0);
    let mut steps = Vec::new();
    steps.push(step(session.call(ROOT_OWNER, index(program, "add"), vec![owned_int(2), owned_int(40)])));
    let adder = session.call(ROOT_OWNER, index(program, "make_adder"), vec![owned_int(5)]).expect("a closure");
    steps.push(step(session.call_closure(ROOT_OWNER, &adder, vec![owned_int(10)], span.clone())));
    steps.push(step(session.call_closure(ROOT_OWNER, &adder, vec![owned_int(1)], span.clone())));
    let thunk = session.call(ROOT_OWNER, index(program, "make_thunk"), vec![owned_int(7)]).expect("a thunk");
    steps.push(step(session.call_closure(ROOT_OWNER, &thunk, Vec::new(), span.clone())));
    let picker = session.call(ROOT_OWNER, index(program, "make_picker"), Vec::new()).expect("a closure");
    steps.push(step(session.call_closure(ROOT_OWNER, &picker, vec![owned_int(1)], span.clone())));
    steps.push(step(session.call_closure(ROOT_OWNER, &picker, vec![owned_int(5)], span.clone())));
    steps.push(step(session.call(ROOT_OWNER, index(program, "pick"), vec![owned_int(3)])));
    steps.push(step(session.call(ROOT_OWNER, index(program, "add"), vec![owned_int(1), owned_int(1)])));
    steps
}

#[test]
fn a_session_on_the_jit_gives_the_interpreters_results() {
    let program = compile("session", SOURCE);
    let entries: Vec<FnId> = ["add", "make_adder", "make_thunk", "make_picker", "pick"].iter().map(|name| index(&program, name)).collect();
    let before = live_objects();

    let mut interp_out: Vec<u8> = Vec::new();
    let interp_steps = {
        let mut runtime = Runtime::new(&program, &mut interp_out, Clock::Real).expect("the initializers run");
        script(runtime.session(), &program)
    };

    let mut jit_out: Vec<u8> = Vec::new();
    let mono = monomorphize(&program, &entries);
    let compiled = Compiled::compile(&mono).expect("the program compiles");
    let jit_steps = {
        let mut runtime = Runtime::with_evaluator(&program, Clock::Real, |state| {
            Box::new(JitEvaluator::new(compiled, &mut jit_out, state))
        })
        .expect("the initializers run");
        script(runtime.session(), &program)
    };

    let values: Vec<&Step> = jit_steps.iter().collect();
    assert_eq!(values[0], &Step::Value("42".into()));
    assert_eq!(values[1], &Step::Value("15".into()));
    assert_eq!(values[2], &Step::Value("6".into()));
    assert_eq!(values[3], &Step::Value("49".into()));
    assert_eq!(values[4], &Step::Value("20".into()));
    assert!(matches!(values[5], Step::Panic(p) if p.code == "E0503"), "the closure panics: {:?}", values[5]);
    assert!(matches!(values[6], Step::Panic(p) if p.code == "E0503"), "the function panics: {:?}", values[6]);
    assert_eq!(values[7], &Step::Value("2".into()));
    assert_eq!(jit_steps, interp_steps);
    assert_eq!(jit_out, interp_out, "the initializer prints once, on both");
    assert_eq!(String::from_utf8(jit_out).expect("text"), "init\n");
    assert_eq!(live_objects(), before, "the sessions leave no object alive");
}

#[test]
fn an_initializer_that_panics_gives_the_same_panic() {
    let source = "let first = [1][3]\n\npub fn main()\n  print(first)\nend\n";
    let program = compile("session_init_panic", source);
    let mut interp_out: Vec<u8> = Vec::new();
    let interp = Runtime::new(&program, &mut interp_out, Clock::Real).err().expect("the initializer panics");

    let mono = monomorphize(&program, &[]);
    let compiled = Compiled::compile(&mono).expect("the program compiles");
    let mut jit_out: Vec<u8> = Vec::new();
    let jit = Runtime::with_evaluator(&program, Clock::Real, |state| Box::new(JitEvaluator::new(compiled, &mut jit_out, state)))
        .err()
        .expect("the initializer panics");
    assert_eq!(jit, interp);
    assert_eq!(jit.code, "E0503");
}
