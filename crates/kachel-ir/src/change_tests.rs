//! The change of a session in place (ADR 0110, #277) with the interpreter on both sides: the state, the globals and the
//! output go on after a change, a refused check changes nothing, and an evaluator that cannot give up its state is kept.

use crate::interp::Machine;
use crate::{lower, ChangeError, Clock, Evaluator, Owned, Panic, Parts, Program, Runtime, ServiceFakes, ROOT_OWNER};
use kachel_sema::{analyze, Arg};
use std::cell::Cell;

const SOURCE: &str = "\
let base = 40
pub fn value()
  base + 2
end
pub fn say()
  print(\"say\")
end
";

fn compile(name: &str, src: &str) -> Program {
    let dir = std::env::temp_dir().join(format!("kachel-change-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    std::fs::write(&file, src).expect("the program is written");
    let analysis = analyze(&[Arg { display: "main.kl".into(), path: file }]).expect("the program is read");
    assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
    lower(&analysis)
}

fn index(program: &Program, name: &str) -> usize {
    program.functions.iter().position(|f| f.name == name).expect("the function exists")
}

/// The change that accepts and moves the state to the interpreter.
fn accept(parts: Parts<'_>, _: ()) -> Box<dyn Evaluator<'_> + '_> {
    parts.into_interpreter()
}

/// An evaluator that keeps its interpreter, but cannot give up its state: `into_parts` gives itself back.
struct Refusing<'a> {
    inner: Box<dyn Evaluator<'a> + 'a>,
}

impl<'a> crate::services::ServiceHost for Refusing<'a> {
    fn state(&self) -> &crate::SessionState {
        self.inner.state()
    }

    fn state_mut(&mut self) -> &mut crate::SessionState {
        self.inner.state_mut()
    }

    fn call_closure(&mut self, f: &Owned, args: Vec<Owned>, span: kachel_diag::Span) -> Result<Owned, Panic> {
        self.inner.call_closure(f, args, span)
    }
}

impl<'a> crate::signal::Host<Owned, Panic> for Refusing<'a> {
    fn run_thunk(&mut self, thunk: &Owned, span: kachel_diag::Span) -> Result<Owned, Panic> {
        self.inner.run_thunk(thunk, span)
    }

    fn run_thunk_in(&mut self, owner: usize, thunk: &Owned, span: kachel_diag::Span) -> Result<Owned, Panic> {
        self.inner.run_thunk_in(owner, thunk, span)
    }
}

impl<'a> Evaluator<'a> for Refusing<'a> {
    fn run_initializers(&mut self) -> Result<(), Panic> {
        self.inner.run_initializers()
    }

    fn call_function(&mut self, func: usize, args: Vec<Owned>) -> Result<Owned, Panic> {
        self.inner.call_function(func, args)
    }

    fn call_instance(&mut self, instance: usize, args: Vec<Owned>) -> Result<Owned, Panic> {
        self.inner.call_instance(instance, args)
    }

    fn flush_output(&mut self) {
        self.inner.flush_output()
    }

    fn globals_view(&self) -> Option<&[Option<Owned>]> {
        None
    }

    fn into_parts(self: Box<Self>) -> Result<Parts<'a>, Box<dyn Evaluator<'a> + 'a>> {
        Err(self)
    }
}

#[test]
fn the_globals_and_the_output_go_on_after_a_change() {
    let program = compile("state-goes-on", SOURCE);
    let mut out = Vec::new();
    let mut runtime = Runtime::new(&program, &mut out, Clock::Real).expect("a runtime");
    let (value, say) = (index(&program, "value"), index(&program, "say"));
    let before = runtime.session().call(ROOT_OWNER, value, Vec::new()).expect("value runs");
    let before = runtime.session().show(&before);
    runtime.session().call(ROOT_OWNER, say, Vec::new()).expect("say runs");
    runtime
        .session()
        .change(
            |program, globals| {
                assert_eq!(globals.len(), program.global_count, "the check sees every global");
                assert!(globals.iter().any(Option::is_some), "the check sees the values of the globals");
                Ok::<(), ()>(())
            },
            accept,
        )
        .expect("the change is made");
    let after = runtime.session().call(ROOT_OWNER, value, Vec::new()).expect("value runs after the change");
    assert_eq!(before, "42");
    assert_eq!(runtime.session().show(&after), before, "the global goes on with its value");
    runtime.session().call(ROOT_OWNER, say, Vec::new()).expect("say runs after the change");
    runtime.session().flush_output();
    drop(runtime);
    assert_eq!(String::from_utf8(out).expect("utf-8"), "say\nsay\n", "the output goes on");
}

#[test]
fn a_refused_check_changes_nothing() {
    let program = compile("refused", SOURCE);
    let mut out = Vec::new();
    let mut runtime = Runtime::new(&program, &mut out, Clock::Real).expect("a runtime");
    let value = index(&program, "value");
    let built = Cell::new(false);
    let result = runtime.session().change(
        |_, _| Err::<(), &str>("the table lacks an entry"),
        |parts, ()| {
            built.set(true);
            parts.into_interpreter()
        },
    );
    assert!(matches!(result, Err(ChangeError::Refused("the table lacks an entry"))), "the check refused");
    assert!(!built.get(), "build is not called after a refusal");
    let after = runtime.session().call(ROOT_OWNER, value, Vec::new()).expect("value still runs");
    assert_eq!(runtime.session().show(&after), "42", "the session goes on as before");
}

#[test]
fn an_evaluator_that_cannot_give_up_its_state_is_kept() {
    let program = compile("not-owned", SOURCE);
    let mut out = Vec::new();
    let mut runtime = Runtime::with_evaluator(&program, Clock::Real, ServiceFakes::default(), |state| {
        Box::new(Refusing { inner: Machine::boxed(&program, &mut out, state) })
    })
    .expect("a runtime");
    let value = index(&program, "value");
    let result = runtime.session().change(|_, _| Ok::<(), ()>(()), accept);
    assert!(matches!(result, Err(ChangeError::NotOwned)), "an evaluator without parts is not changed");
    let after = runtime.session().call(ROOT_OWNER, value, Vec::new()).expect("value still runs");
    assert_eq!(runtime.session().show(&after), "42", "the session goes on with the evaluator it kept");
}
