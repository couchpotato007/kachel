//! A session on the JIT (ADR 0049): a program without UI constructs gives the same results in a session on the JIT as in a
//! session on the interpreter. The session calls function instances with arguments, closure objects and thunks, and its
//! top-level lets are set once, when it starts. A panic comes back as the same `Panic` on both.

use crate::{Compiled, JitEvaluator};
use kachel_diag::{span_of, Span};
use kachel_ir::{
    lower, monomorphize, owned_int, owned_signal, Clock, FnId, Owned, Panic, Program, Runtime, Session, ROOT_OWNER,
};
use kachel_rt::{live_objects, value_ops};
use kachel_sema::{analyze, Arg};
use kachel_ui::{Facts, Kind, Node, Tree};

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
pub(crate) fn compile(name: &str, source: &str) -> Program {
    let dir = std::env::temp_dir().join(format!("kachel-jit-session-{}-{name}", std::process::id()));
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

pub(crate) fn index(program: &Program, name: &str) -> FnId {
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

/// The calls a session makes: function instances with arguments, closure objects made by a function, thunks, a panic in
/// a function and in a closure, and a call after the panics (the session still works).
fn script(session: &mut Session, program: &Program) -> Vec<Step> {
    let span: Span = span_of("", 0..0);
    let mut steps = Vec::new();
    steps.push(step(session.call(ROOT_OWNER, index(program, "add"), vec![owned_int(2), owned_int(40)])));
    let adder = session.call(ROOT_OWNER, index(program, "make_adder"), vec![owned_int(5)]).expect("a closure");
    steps.push(step(session.call_closure(ROOT_OWNER, &adder, vec![owned_int(10)], span)));
    steps.push(step(session.call_closure(ROOT_OWNER, &adder, vec![owned_int(1)], span)));
    let thunk = session.call(ROOT_OWNER, index(program, "make_thunk"), vec![owned_int(7)]).expect("a thunk");
    steps.push(step(session.call_closure(ROOT_OWNER, &thunk, Vec::new(), span)));
    let picker = session.call(ROOT_OWNER, index(program, "make_picker"), Vec::new()).expect("a closure");
    steps.push(step(session.call_closure(ROOT_OWNER, &picker, vec![owned_int(1)], span)));
    steps.push(step(session.call_closure(ROOT_OWNER, &picker, vec![owned_int(5)], span)));
    steps.push(step(session.call(ROOT_OWNER, index(program, "pick"), vec![owned_int(3)])));
    steps.push(step(session.call(ROOT_OWNER, index(program, "add"), vec![owned_int(1), owned_int(1)])));
    steps
}

#[test]
fn a_session_on_the_jit_gives_the_interpreters_results() {
    let program = compile("session", SOURCE);
    let entries: Vec<FnId> =
        ["add", "make_adder", "make_thunk", "make_picker", "pick"].iter().map(|name| index(&program, name)).collect();
    let before = live_objects();

    let mut interp_out: Vec<u8> = Vec::new();
    let interp_steps = {
        let mut runtime = Runtime::new(&program, &mut interp_out, Clock::Real).expect("the initializers run");
        script(runtime.session(), &program)
    };

    let mut jit_out: Vec<u8> = Vec::new();
    let mono = monomorphize(&program, &entries);
    let compiled = Compiled::compile_session(&mono).expect("the program compiles");
    let jit_steps = {
        let mut runtime = Runtime::with_evaluator(&program, Clock::Real, None, |state| {
            Box::new(JitEvaluator::new(compiled, &program, &mut jit_out, state))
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
    let compiled = Compiled::compile_session(&mono).expect("the program compiles");
    let mut jit_out: Vec<u8> = Vec::new();
    let jit = Runtime::with_evaluator(&program, Clock::Real, None, |state| {
        Box::new(JitEvaluator::new(compiled, &program, &mut jit_out, state))
    })
    .err()
    .expect("the initializer panics");
    assert_eq!(jit, interp);
    assert_eq!(jit.code, "E0503");
}

// The signal nodes (ADR 0049, 69-C): `state`, `derived`, tracked and untracked reads and writes. The programs here are
// built as IR: the functions that make a `state` or a `derived` value are ordinary functions of the IR, and the session
// runs them on both backends. Components with signals are the component tests at the end of this file.

use kachel_ir::{BinOp, Builtin, Expr, ExprKind, Function, NodeId, Stmt, StrPart, Ty};
use std::sync::Arc;

fn sig_span() -> Span {
    span_of("", 0..0)
}

fn sig_expr(ty: Ty, kind: ExprKind) -> Expr {
    Expr { ty: ty.into(), span: sig_span(), kind }
}

fn sig_int(n: i64) -> Expr {
    sig_expr(Ty::Int, ExprKind::Int(n))
}

fn sig_local(slot: usize, ty: Ty) -> Expr {
    sig_expr(ty, ExprKind::Local(slot))
}

fn sig_signal(slot: usize, ty: Ty) -> Expr {
    sig_expr(ty, ExprKind::Signal(slot))
}

fn sig_binary(op: BinOp, lhs: Expr, rhs: Expr) -> Expr {
    sig_expr(Ty::Int, ExprKind::Binary { op, lhs: Box::new(lhs), rhs: Box::new(rhs) })
}

fn sig_block(stmts: Vec<Stmt>, tail: Option<Expr>, ty: Ty) -> Expr {
    sig_expr(ty, ExprKind::Block { stmts, tail: tail.map(Box::new) })
}

/// `print(arg)` as a statement: a `derived` value that prints shows each time it is computed, on both backends.
fn sig_print(arg: Expr) -> Stmt {
    let callee = sig_expr(Ty::Unit, ExprKind::Builtin(Builtin::Print));
    Stmt::Expr(sig_expr(Ty::Unit, ExprKind::Call { callee: Box::new(callee), args: vec![arg], tail: false }))
}

fn sig_function(
    name: &str,
    params: Vec<Ty>,
    ret: Ty,
    captures: Vec<usize>,
    capture_tys: Vec<Ty>,
    slots: usize,
    mut body: Expr,
) -> Function {
    body.ty = ret.clone().into();
    Function {
        name: name.into(),
        file: "signals.kl".into(),
        ty: Ty::Fn(params.clone(), Box::new(ret)),
        params: params.len(),
        slots,
        captures,
        capture_tys,
        body,
    }
}

/// A closure of no parameters that computes `body`, and captures the signal in slot 0 of its creating frame.
fn sig_thunk(name: &str, ret: Ty, body: Expr) -> Function {
    sig_function(name, Vec::new(), ret, vec![0], vec![Ty::Signal], 1, body)
}

/// `fn make(s: signal): signal` that makes `derived x = <lambda func>` over `s` and gives its handle.
fn sig_make_derived(name: &str, func: usize, ret: Ty) -> Function {
    let thunk = sig_expr(Ty::Fn(Vec::new(), Box::new(ret)), ExprKind::Lambda { func, captures: vec![0] });
    let make = ExprKind::NewDerived { thunk: Box::new(thunk), name: Arc::from(name) };
    let body = sig_block(
        vec![Stmt::Let { slot: 1, value: sig_expr(Ty::Signal, make) }],
        Some(sig_local(1, Ty::Signal)),
        Ty::Signal,
    );
    sig_function(name, vec![Ty::Signal], Ty::Signal, Vec::new(), Vec::new(), 2, body)
}

/// `fn make(start: t): signal` that makes `state x = start` and gives its handle.
fn sig_make_state(name: &str, ty: Ty, label: &str) -> Function {
    let make = ExprKind::NewState {
        value: Box::new(sig_local(0, ty.clone())),
        name: Arc::from(label),
        schema: None,
        ty: None,
    };
    let body = sig_block(
        vec![Stmt::Let { slot: 1, value: sig_expr(Ty::Signal, make) }],
        Some(sig_local(1, Ty::Signal)),
        Ty::Signal,
    );
    sig_function(name, vec![ty], Ty::Signal, Vec::new(), Vec::new(), 2, body)
}

/// `fn write(s: signal, v: t)`: a write of the state, outside any computation.
fn sig_write(name: &str, ty: Ty, label: &str) -> Function {
    let write = Stmt::WriteState { slot: 0, value: sig_local(1, ty.clone()), name: Arc::from(label), span: sig_span() };
    sig_function(
        name,
        vec![Ty::Signal, ty],
        Ty::Unit,
        Vec::new(),
        Vec::new(),
        2,
        sig_block(vec![write], None, Ty::Unit),
    )
}

/// `fn read(s: signal): t`: the tracked read of the state.
fn sig_read(name: &str, ty: Ty) -> Function {
    sig_function(name, vec![Ty::Signal], ty.clone(), Vec::new(), Vec::new(), 1, sig_signal(0, ty))
}

/// The signal program of the session tests: integer and string states, `derived` values that print when they are
/// computed, a chain of them, writes that recompute them, and derived values that panic (a division by zero, and a write
/// in a computation, E0510). Its entries are the functions a session calls.
fn signal_program() -> Program {
    let twice = || sig_binary(BinOp::Mul, sig_signal(0, Ty::Int), sig_int(2));
    let bad_write = Stmt::WriteState { slot: 0, value: sig_int(1), name: Arc::from("count"), span: sig_span() };
    let bad_text_write = Stmt::WriteState {
        slot: 0,
        value: sig_expr(Ty::Str, ExprKind::Str(vec![StrPart::Text(Arc::from("written"))])),
        name: Arc::from("text"),
        span: sig_span(),
    };
    let functions = vec![
        sig_make_state("make_count", Ty::Int, "count"), // 0
        sig_read("read", Ty::Int),                      // 1
        sig_write("write", Ty::Int, "count"),           // 2
        sig_thunk("twice", Ty::Int, sig_block(vec![sig_print(twice())], Some(twice()), Ty::Int)), // 3
        sig_make_derived("make_twice", 3, Ty::Int),     // 4
        sig_thunk("ratio", Ty::Int, sig_binary(BinOp::Div, sig_int(100), sig_signal(0, Ty::Int))), // 5
        sig_make_derived("make_ratio", 5, Ty::Int),     // 6
        sig_thunk("bad", Ty::Int, sig_block(vec![bad_write], Some(sig_int(0)), Ty::Int)), // 7
        sig_make_derived("make_bad", 7, Ty::Int),       // 8
        sig_make_state("make_text", Ty::Str, "text"),   // 9
        sig_read("read_text", Ty::Str),                 // 10
        sig_write("write_text", Ty::Str, "text"),       // 11
        sig_thunk(
            "bad_text",
            Ty::Str,
            sig_block(vec![bad_text_write], Some(sig_expr(Ty::Str, ExprKind::Str(Vec::new()))), Ty::Str),
        ), // 12
        sig_make_derived("make_bad_text", 12, Ty::Str), // 13
    ];
    Program {
        shader_functions: Vec::new(),
        functions,
        global_count: 0,
        inits: Vec::new(),
        fonts: None,
        system_fonts: std::sync::Arc::default(),
        unknown_fonts: Vec::new(),
        main: None,
        enums: Vec::new(),
        tests: Vec::new(),
        components: Vec::new(),
        sources: Vec::new(),
        compiled_files: Vec::new(),
        shaders: Default::default(),
        images: Default::default(),
        root_dir: Default::default(),
    }
}

/// The handle a session call gave back for a signal.
fn handle(owned: &Owned) -> NodeId {
    NodeId::from_word(owned.words()[0])
}

/// A string value, for the session's calls.
fn owned_text(s: &str) -> Owned {
    Owned::new(vec![kachel_rt::str_new(s)], kachel_rt::type_info(&Ty::Str))
}

/// The steps of the integer signal script. Every write, read and flush is a step, in order: the expected values are in
/// the tests.
fn signal_script(session: &mut Session, program: &Program) -> Vec<Step> {
    let mut steps = Vec::new();
    let call =
        |session: &mut Session, name: &str, args: Vec<Owned>| session.call(ROOT_OWNER, index(program, name), args);
    let s = handle(&call(session, "make_count", vec![owned_int(5)]).expect("a state"));
    let d = handle(&call(session, "make_twice", vec![owned_signal(s)]).expect("a derived value"));
    let dd = handle(&call(session, "make_twice", vec![owned_signal(d)]).expect("a derived chain"));
    steps.push(step(call(session, "read", vec![owned_signal(dd)]))); // 0: 20
    steps.push(step(call(session, "write", vec![owned_signal(s), owned_int(7)]).map(|_| owned_int(0)))); // 1
    session.flush(); // recomputes d and dd: 14, 28
    steps.push(step(call(session, "read", vec![owned_signal(dd)]))); // 2: 28
    steps.push(step(call(session, "write", vec![owned_signal(s), owned_int(9)]).map(|_| owned_int(0)))); // 3
    steps.push(step(session.peek(d))); // 4: 14, what d holds before anything refreshes it
    steps.push(step(session.read_untracked(d))); // 5: 18, refreshed (prints 18), no dependency made
    session.flush(); // dd is recomputed: 36
    steps.push(step(call(session, "read", vec![owned_signal(d)]))); // 6: 18
    let bad = handle(&call(session, "make_bad", vec![owned_signal(s)]).expect("a derived value"));
    steps.push(step(call(session, "read", vec![owned_signal(bad)]))); // 7: E0510
    let ratio = handle(&call(session, "make_ratio", vec![owned_signal(s)]).expect("a derived value"));
    steps.push(step(call(session, "read", vec![owned_signal(ratio)]))); // 8: 11
    steps.push(step(call(session, "write", vec![owned_signal(s), owned_int(0)]).map(|_| owned_int(0)))); // 9
    session.flush(); // the division by zero is stored by the flush
    steps.push(step(call(session, "read", vec![owned_signal(ratio)]))); // 10: E0502
    steps.push(step(call(session, "write", vec![owned_signal(s), owned_int(4)]).map(|_| owned_int(0)))); // 11
    session.flush();
    steps.push(step(call(session, "read", vec![owned_signal(ratio)]))); // 12: 25
    steps
}

/// The steps of the text script: a string state written and read, and a write in a derived value that fails.
fn text_script(session: &mut Session, program: &Program) -> Vec<Step> {
    let mut steps = Vec::new();
    let call =
        |session: &mut Session, name: &str, args: Vec<Owned>| session.call(ROOT_OWNER, index(program, name), args);
    let s = handle(&call(session, "make_text", vec![owned_text("hello")]).expect("a state"));
    steps.push(step(call(session, "write_text", vec![owned_signal(s), owned_text("world")]).map(|_| owned_int(0)))); // 0
    steps.push(step(call(session, "read_text", vec![owned_signal(s)]))); // 1: world
    let bad = handle(&call(session, "make_bad_text", vec![owned_signal(s)]).expect("a derived value"));
    steps.push(step(call(session, "read_text", vec![owned_signal(bad)]))); // 2: E0510
    steps
}

/// Runs `script` on the interpreter and on the JIT (a session each), with the output of each.
fn run_signals(
    script: fn(&mut Session, &Program) -> Vec<Step>,
    program: &Program,
    entries: &[FnId],
) -> ((Vec<Step>, String), (Vec<Step>, String)) {
    let mut interp_out: Vec<u8> = Vec::new();
    let interp = {
        let mut runtime = Runtime::new(program, &mut interp_out, Clock::Real).expect("the initializers run");
        script(runtime.session(), program)
    };
    let mono = monomorphize(program, entries);
    let compiled = Compiled::compile_session(&mono).expect("the signal program compiles");
    let mut jit_out: Vec<u8> = Vec::new();
    let jit = {
        let mut runtime = Runtime::with_evaluator(program, Clock::Real, None, |state| {
            Box::new(JitEvaluator::new(compiled, program, &mut jit_out, state))
        })
        .expect("the initializers run");
        script(runtime.session(), program)
    };
    ((interp, String::from_utf8(interp_out).expect("text")), (jit, String::from_utf8(jit_out).expect("text")))
}

#[test]
fn signals_on_the_jit_agree_with_the_interpreter_in_values_recomputations_and_panics() {
    let program = signal_program();
    let entries: Vec<FnId> = ["make_count", "make_twice", "read", "write", "make_bad", "make_ratio"]
        .iter()
        .map(|name| index(&program, name))
        .collect();
    let ((interp, interp_out), (jit, jit_out)) = run_signals(signal_script, &program, &entries);
    assert_eq!(jit, interp, "the values and the panics of the steps");
    assert_eq!(jit_out, interp_out, "the output: each recomputation prints on both backends");
    assert_eq!(
        jit_out, "10\n20\n14\n28\n18\n36\n0\n0\n8\n16\n",
        "the recomputations: the chain at creation, at each flush, and once per untracked refresh"
    );
    let values: Vec<&Step> = jit.iter().collect();
    assert_eq!(values[0], &Step::Value("20".into()));
    assert_eq!(values[2], &Step::Value("28".into()));
    assert_eq!(values[4], &Step::Value("14".into()), "a peek shows the value stored before the refresh");
    assert_eq!(values[5], &Step::Value("18".into()), "an untracked read refreshes the value");
    assert_eq!(values[6], &Step::Value("18".into()));
    assert!(matches!(values[7], Step::Panic(p) if p.code == "E0510"), "a write in a derived value: {:?}", values[7]);
    assert_eq!(values[8], &Step::Value("11".into()));
    assert!(
        matches!(values[10], Step::Panic(p) if p.code == "E0502"),
        "a division by zero, stored by the flush: {:?}",
        values[10]
    );
    assert_eq!(values[12], &Step::Value("25".into()));
}

#[test]
fn a_session_of_signals_gives_back_every_object_it_made_on_the_thread_that_ran_it() {
    let program = signal_program();
    let entries: Vec<FnId> =
        ["make_text", "write_text", "read_text", "make_bad_text"].iter().map(|name| index(&program, name)).collect();
    let before = live_objects();
    let mono = monomorphize(&program, &entries);
    let compiled = Compiled::compile_session(&mono).expect("the signal program compiles");
    let mut jit_out: Vec<u8> = Vec::new();
    {
        let mut runtime = Runtime::with_evaluator(&program, Clock::Real, None, |state| {
            Box::new(JitEvaluator::new(compiled, &program, &mut jit_out, state))
        })
        .expect("the initializers run");
        let steps = text_script(runtime.session(), &program);
        assert_eq!(steps[0], Step::Value("0".into()));
        assert_eq!(steps[1], Step::Value("world".into()));
        assert!(
            matches!(&steps[2], Step::Panic(p) if p.code == "E0510"),
            "a write of a string in a derived value: {:?}",
            steps[2]
        );
    }
    assert_eq!(live_objects(), before, "the session leaves no object alive, its states and derived values included");
}

// The components (ADR 0049, 69-D): elements, regions, component calls with props and defaults, and the error placeholder
// of a component that panics while it is built. A session builds the tree of a component through the UI tree
// (`kachel_ui::Tree`), on the JIT and on the interpreter, and the two element trees must be the same.

const COMPONENT_SOURCE: &str = r#"component Badge({label = "", n = 0})
  Text { text = "{label}: {n}" }
end

component Boom({n = 0})
  let half = 10 / n
  Text { text = "{half}" }
end

component Panel({start = 1})
  state count = start
  derived even = count % 2 == 0
  derived shown = [count, count + 1]
  Column { gap = 4px,
    Badge { label = "count", n = count },
    Badge { n = 9 },
    if even then
      Text { text = "even" },
    else
      Text { text = "odd" },
    end,
    match count
      1 => Text { text = "one" }
      n if n > 2 => Text { text = "big" }
      _ => Text { text = "other" }
    end,
    for i in shown key i do
      Text { text = "item {i}" },
    end,
    for (k, s) in [(1, "a"), (2, "b")] key k do
      Text { text = "{k}{s}" },
    end,
    Boom { n = count - 1 },
    Text { text = "+", on_click = fn() count = count + 1 end },
  }
end
"#;

fn fake_clock() -> Clock {
    Clock::Fake(kachel_ir::Fake { start: 0, until: 60_000, zone: None })
}

/// The functions a session calls for the components of `program`: each component's body and its prop defaults.
fn component_entries(program: &Program) -> Vec<FnId> {
    program
        .components
        .iter()
        .flat_map(|c| std::iter::once(c.function).chain(c.props.iter().filter_map(|p| p.default)))
        .collect()
}

fn component_named<'p>(program: &'p Program, name: &str) -> &'p kachel_ir::Component {
    program
        .components
        .iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("the program has no component `{name}`"))
}

/// The values of named signals, as text: each value as `show` gives it (a `Debug` of an object would show its address).
fn named_text(named: &[(std::sync::Arc<str>, Owned)]) -> String {
    let items: Vec<String> = named
        .iter()
        .map(|(name, value)| format!("{name}={}", value_ops::show(value.info().ty(), value.words())))
        .collect();
    items.join(", ")
}

/// The text of the tree of `tree` (its snapshot), as `node_text` writes it.
fn snapshot_text(tree: &Tree<'_, '_>, out: &mut String) {
    let (node, facts) = tree.snapshot();
    node_text(&node, &facts, 0, out);
}

/// The text of a scene node and its children: its kind, its props as values, and the signals its bindings read. The
/// props, the bindings and the scope of a node are its facts.
fn node_text(node: &Node, facts: &Facts, depth: usize, out: &mut String) {
    let fact = facts.get(&node.ident).expect("a node has its facts");
    let kind = match (&node.data.kind, &fact.scope) {
        (Kind::Component { .. }, Some(scope)) => format!(
            "Component {} at {} state[{}] derived[{}]",
            scope.component,
            scope.path,
            named_text(&scope.state),
            named_text(&scope.derived)
        ),
        (other, _) => format!("{other:?}"),
    };
    let props: Vec<String> = fact
        .props
        .iter()
        .map(|(name, value)| format!("{name}={}", value_ops::show(value.info().ty(), value.words())))
        .collect();
    out.push_str(&format!("{:indent$}{kind} [{}] {:?}\n", "", props.join(", "), fact.deps, indent = depth * 2));
    for child in &node.children {
        node_text(child, facts, depth + 1, out);
    }
}

/// The trees of `Panel` in a session: built, then after its state is set, as texts.
fn panel_steps<'a>(program: &'a Program, runtime: &mut Runtime<'a>) -> Vec<String> {
    let mut tree = Tree::new(runtime, program);
    tree.build_root(component_named(program, "Panel"), Vec::new());
    let mut steps = Vec::new();
    let mut text = String::new();
    snapshot_text(&tree, &mut text);
    steps.push(text);
    tree.set_state("Panel", "count", "4").expect("the state is set");
    let mut text = String::new();
    snapshot_text(&tree, &mut text);
    steps.push(text);
    steps
}

#[test]
fn a_component_tree_on_the_jit_is_the_tree_of_the_interpreter() {
    let program = compile("components", COMPONENT_SOURCE);
    let entries = component_entries(&program);

    let mut interp_out: Vec<u8> = Vec::new();
    let interp = {
        let mut runtime = Runtime::new(&program, &mut interp_out, fake_clock()).expect("the initializers run");
        panel_steps(&program, &mut runtime)
    };

    let mono = monomorphize(&program, &entries);
    let compiled = Compiled::compile_session(&mono).expect("the components compile");
    let mut jit_out: Vec<u8> = Vec::new();
    let jit = {
        let mut runtime = Runtime::with_evaluator(&program, fake_clock(), None, |state| {
            Box::new(JitEvaluator::new(compiled, &program, &mut jit_out, state))
        })
        .expect("the initializers run");
        panel_steps(&program, &mut runtime)
    };

    assert_eq!(jit, interp, "the element trees of the JIT and the interpreter");
    assert_eq!(jit_out, interp_out, "the output of the two sessions");
    assert!(jit[0].contains("E0502"), "the panicking child is an error placeholder: {}", jit[0]);
    assert!(jit[1].contains("E0502"), "the child is still a placeholder after the state is set: {}", jit[1]);
    assert!(jit[0].contains("text: \": 9\""), "the omitted prop takes its default: {}", jit[0]);
    assert!(jit[0].contains("text: \"one\""), "the match takes the branch of 1: {}", jit[0]);
    assert!(jit[1].contains("text: \"big\""), "the match takes the branch of 4: {}", jit[1]);
    assert!(
        jit[0].contains("text: \"1a\"") && jit[0].contains("text: \"2b\""),
        "the tuple pattern of a for: {}",
        jit[0]
    );
}

#[test]
fn a_component_tree_on_the_jit_gives_back_every_object_it_made() {
    let program = compile("components_leak", COMPONENT_SOURCE);
    let entries = component_entries(&program);
    let before = live_objects();
    let mono = monomorphize(&program, &entries);
    let compiled = Compiled::compile_session(&mono).expect("the components compile");
    let mut jit_out: Vec<u8> = Vec::new();
    {
        let mut runtime = Runtime::with_evaluator(&program, fake_clock(), None, |state| {
            Box::new(JitEvaluator::new(compiled, &program, &mut jit_out, state))
        })
        .expect("the initializers run");
        let steps = panel_steps(&program, &mut runtime);
        assert!(steps[0].contains("E0502"));
    }
    assert_eq!(
        live_objects(),
        before,
        "the tree leaves no object alive: its state, derived values, regions and placeholder included"
    );
}

/// A component whose button writes its state and then panics: the writes of a handler that panics are discarded
/// (ADR 0009, ADR 0031), as the interpreter discards them.
const CLICKER_SOURCE: &str = r#"component Clicker()
  state n = 0
  Row { gap = 6px,
    Text { text = "ok", on_click = fn() n = n + 1 end },
    Text { text = "boom", on_click = fn()
      n = n + 100
      panic("boom")
    end },
  }
end
"#;

/// The `on_click` handlers of a scene, in order.
fn handlers_of(node: &Node, facts: &Facts, out: &mut Vec<Owned>) {
    if let Some(value) = facts.prop(&node.ident, "on_click") {
        out.push(value.clone());
    }
    for child in &node.children {
        handlers_of(child, facts, out);
    }
}

/// Clicks the `boom` and then the `ok` button, as the UI runs a handler: as a transaction of its writes. The text of the
/// scene is taken after each click, with the code of its panic if it has one.
fn click_steps<'a>(program: &'a Program, runtime: &mut Runtime<'a>) -> Vec<String> {
    let mut tree = Tree::new(runtime, program);
    tree.build_root(component_named(program, "Clicker"), Vec::new());
    let mut handlers = Vec::new();
    let (node, facts) = tree.snapshot();
    handlers_of(&node, &facts, &mut handlers);
    let mut steps = Vec::new();
    for handler in [handlers[1].clone(), handlers[0].clone()] {
        let session = tree.runtime().session();
        session.begin_writes();
        let outcome = session.call_closure(ROOT_OWNER, &handler, Vec::new(), span_of("", 0..0));
        match &outcome {
            Ok(_) => session.commit_writes(),
            Err(_) => session.rollback_writes(),
        }
        steps.push(match outcome {
            Ok(_) => "ok".to_string(),
            Err(panic) => panic.code.to_string(),
        });
        let mut text = String::new();
        snapshot_text(&tree, &mut text);
        steps.push(text);
    }
    steps
}

#[test]
fn a_click_handler_that_panics_discards_its_writes_on_both_backends() {
    let program = compile("clicker", CLICKER_SOURCE);
    let entries = component_entries(&program);

    let mut interp_out: Vec<u8> = Vec::new();
    let interp = {
        let mut runtime = Runtime::new(&program, &mut interp_out, fake_clock()).expect("the initializers run");
        click_steps(&program, &mut runtime)
    };

    let mono = monomorphize(&program, &entries);
    let compiled = Compiled::compile_session(&mono).expect("the components compile");
    let mut jit_out: Vec<u8> = Vec::new();
    let jit = {
        let mut runtime = Runtime::with_evaluator(&program, fake_clock(), None, |state| {
            Box::new(JitEvaluator::new(compiled, &program, &mut jit_out, state))
        })
        .expect("the initializers run");
        click_steps(&program, &mut runtime)
    };

    assert_eq!(jit, interp, "the clicks of the JIT and the interpreter");
    assert_eq!(jit[0], "E0505", "the handler that writes and panics panics: {jit:?}");
    assert!(jit[1].contains("n=0"), "its write is discarded: {}", jit[1]);
    assert_eq!(jit[2], "ok", "the handler that does not panic runs");
    assert!(jit[3].contains("n=1"), "its write is kept: {}", jit[3]);
}

#[test]
fn a_click_on_the_jit_gives_back_every_object_it_made_even_when_a_handler_panics() {
    let program = compile("clicker_leak", CLICKER_SOURCE);
    let entries = component_entries(&program);
    let before = live_objects();
    let mono = monomorphize(&program, &entries);
    let compiled = Compiled::compile_session(&mono).expect("the components compile");
    let mut jit_out: Vec<u8> = Vec::new();
    {
        let mut runtime = Runtime::with_evaluator(&program, fake_clock(), None, |state| {
            Box::new(JitEvaluator::new(compiled, &program, &mut jit_out, state))
        })
        .expect("the initializers run");
        let steps = click_steps(&program, &mut runtime);
        assert_eq!(steps[0], "E0505", "the panicking handler ran: {steps:?}");
    }
    assert_eq!(live_objects(), before, "the clicks leave no object alive, the panicked handler's included");
}

/// A `for` with a tuple pattern and with a record pattern, as the interpreter's tests have them (ADR 0028, amendment).
const TUPLE_FOR: &str = r#"fn label(v: int): string
  print("label")
  show(v)
end

component Host()
  state rows = [(1, 10), (2, 20)]
  Column {
    for (i, w) in rows key i do
      Text { text = label(w) }
    end,
  }
end
"#;

const RECORD_FOR: &str = r#"fn label(v: int): string
  print("label")
  show(v)
end

component Host()
  state rows = [{id = 1, v = 10}, {id = 2, v = 20}]
  Column {
    for {id, v} in rows key id do
      Text { text = label(v) }
    end,
  }
end
"#;

/// A `for` whose destructured items each hold a `Tally` with a `state` of its own.
const TUPLE_TALLY: &str = r#"component Tally({label = ""})
  state n = 0
  Column {
    Text { text = label },
    Text { text = "up", on_click = fn() n = n + 1 end },
  }
end

component Host()
  state rows = [(1, 10)]
  Column {
    for (i, w) in rows key i do
      Tally { label = show(w) }
    end,
  }
end
"#;

const RECORD_TALLY: &str = r#"component Tally({label = ""})
  state n = 0
  Column {
    Text { text = label },
    Text { text = "up", on_click = fn() n = n + 1 end },
  }
end

component Host()
  state rows = [{id = 1, v = 10}]
  Column {
    for {id, v} in rows key id do
      Tally { label = show(v) }
    end,
  }
end
"#;

/// Builds `Host` of `program` on the JIT, runs `steps` on its tree, and gives what `steps` gives with the output.
fn with_host_on_jit<T>(program: &Program, steps: impl FnOnce(&mut Tree) -> T) -> (T, String) {
    let mono = monomorphize(program, &component_entries(program));
    let compiled = Compiled::compile_session(&mono).expect("the components compile");
    let mut out: Vec<u8> = Vec::new();
    let result = {
        let mut runtime = Runtime::with_evaluator(program, fake_clock(), None, |state| {
            Box::new(JitEvaluator::new(compiled, program, &mut out, state))
        })
        .expect("the initializers run");
        let mut tree = Tree::new(&mut runtime, program);
        tree.build_root(component_named(program, "Host"), Vec::new());
        steps(&mut tree)
    };
    (result, String::from_utf8(out).expect("utf-8"))
}

/// The `n` state of the instance at `path`, as JSON.
fn state_n(tree: &Tree, path: &str) -> String {
    let (state, _) = tree.state_of(path).expect("the instance is at its path");
    let (_, n) = state.iter().find(|(name, _)| &**name == "n").expect("n is a state");
    kachel_ir::to_json_value(n).to_string()
}

#[test]
fn a_changed_destructured_item_on_the_jit_runs_only_its_bindings() {
    for (name, source, rows) in [
        ("tuple_for_items", TUPLE_FOR, "[[1,10],[2,99]]"),
        ("record_for_items", RECORD_FOR, r#"[{"id":1,"v":10},{"id":2,"v":99}]"#),
    ] {
        let program = compile(name, source);
        let ((before, after), out) = with_host_on_jit(&program, |tree| {
            let mut before = String::new();
            snapshot_text(&tree, &mut before);
            tree.set_state("Host", "rows", rows).expect("the state is set");
            let mut after = String::new();
            snapshot_text(&tree, &mut after);
            (before, after)
        });
        assert_eq!(before.matches("Text").count(), 2, "{name}: two items: {before}");
        assert_eq!(after.matches("Text").count(), 2, "{name}: both keys are kept: {after}");
        assert_eq!(
            out, "label\nlabel\nlabel\n",
            "{name}: two bindings run when built, and after the change only the changed item's"
        );
    }
}

#[test]
fn a_destructured_item_on_the_jit_keeps_its_component_and_state_when_its_value_changes() {
    for (name, source, rows) in
        [("tuple_tally_items", TUPLE_TALLY, "[[1,99]]"), ("record_tally_items", RECORD_TALLY, r#"[{"id":1,"v":99}]"#)]
    {
        let program = compile(name, source);
        let ((before, after), _) = with_host_on_jit(&program, |tree| {
            tree.set_state("Host/Tally[1]", "n", "3").expect("the state is set");
            let before = state_n(tree, "Host/Tally[1]");
            tree.set_state("Host", "rows", rows).expect("the state is set");
            (before, state_n(tree, "Host/Tally[1]"))
        });
        assert_eq!(before, "3", "{name}");
        assert_eq!(after, "3", "{name}: the instance of the changed item is kept with its state");
    }
}
