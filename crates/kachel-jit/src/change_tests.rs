//! The change of a running shell to compiled code (ADR 0110, #277): the closure table of a compilation, the change, and the
//! compile on a thread.

use crate::session_tests::{compile, index};
use crate::{ClosureEntry, Compiled, EntryKey, JitCache};
use kachel_ir::monomorphize;

const SOURCE: &str = "\
pub fn make_adder(n: int)
  fn(x) x + n end
end
";

#[test]
fn the_closure_table_is_made_only_when_asked() {
    let program = compile("change-table", SOURCE);
    let mono = monomorphize(&program, &[index(&program, "make_adder")]);
    let quiet = Compiled::compile_session(&mono).expect("the program compiles");
    assert!(quiet.closure_table().is_empty(), "no table without a request");
    let asked = Compiled::compile_session_with_table(&mono, &mut JitCache::default()).expect("the program compiles");
    let lambdas: Vec<_> =
        asked.closure_table().iter().filter(|e| matches!(e.key, EntryKey::Instance { lambda: true, .. })).collect();
    assert_eq!(lambdas.len(), 1, "the lambda of make_adder has its entry");
    assert_eq!(lambdas[0].env.len(), 1, "the entry has the environment of the lambda: n");
}

use crate::pending::{spawn, Outcome, Pending};
use crate::JitError;
use kachel_ir::monomorphize_all_lets;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::Arc;

fn outcome_name(outcome: &Outcome) -> &'static str {
    match outcome {
        Outcome::Compiled(_) => "compiled",
        Outcome::Cancelled => "cancelled",
        Outcome::Failed(_) => "failed",
    }
}

#[test]
fn a_compile_on_a_thread_is_the_compile_made_here() {
    let program = Arc::new(compile("change-thread", SOURCE));
    let entries = vec![index(&program, "make_adder")];
    let here = Compiled::compile_session(&monomorphize_all_lets(&program, &entries)).expect("the program compiles");
    let pending = Pending::start(Arc::clone(&program), entries, JitCache::default(), Box::new(|| {}));
    let finished = pending.take();
    match finished.outcome {
        Outcome::Compiled(compiled) => {
            assert_eq!(compiled.compiled_instances(), here.compiled_instances(), "the same instances are compiled");
        }
        other => panic!("expected a compiled program, got {}", outcome_name(&other)),
    }
}

#[test]
fn a_compile_cancelled_before_it_runs_gives_cancelled_and_the_cache_back() {
    let program = Arc::new(compile("change-cancel", SOURCE));
    let entries = vec![index(&program, "make_adder")];
    let pending = spawn(
        Arc::clone(&program),
        entries.clone(),
        JitCache::default(),
        Box::new(|| {}),
        Arc::new(AtomicBool::new(true)),
        crate::PROGRAM_STACK,
        false,
    );
    let mut finished = pending.take();
    assert_eq!(outcome_name(&finished.outcome), "cancelled");
    let mono = monomorphize_all_lets(&program, &entries);
    let again = Compiled::compile_session_with_table(&mono, &mut finished.cache).expect("the cache is usable");
    assert!(again.compiled_instances() > 0, "the cache compiles what the cancelled compile did not");
}

#[test]
fn a_panic_of_the_thread_is_an_error_result() {
    let program = Arc::new(compile("change-panic", SOURCE));
    // An entry that is not a function of the program makes the monomorphization of the thread panic.
    let pending = Pending::start(program, vec![usize::MAX], JitCache::default(), Box::new(|| {}));
    match pending.take().outcome {
        Outcome::Failed(JitError::Panic(panic)) => assert_eq!(panic.code, "E0026", "{}", panic.message),
        other => panic!("expected an error result, got {}", outcome_name(&other)),
    }
}

#[test]
fn a_dropped_pending_joins_its_thread() {
    let program = Arc::new(compile("change-drop", SOURCE));
    let token = Arc::new(());
    let held = Arc::clone(&token);
    let pending = Pending::start(program, vec![0], JitCache::default(), Box::new(move || drop(Arc::clone(&held))));
    drop(pending);
    assert_eq!(Arc::strong_count(&token), 1, "the thread has ended and let go of the wake callback");
}

#[test]
fn ready_is_true_once_the_wake_has_run_and_the_result_is_taken() {
    let program = Arc::new(compile("change-ready", SOURCE));
    let woke = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&woke);
    let pending = Pending::start(
        program,
        vec![0],
        JitCache::default(),
        Box::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }),
    );
    while !pending.ready() {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(woke.load(Ordering::SeqCst), 1, "the wake ran once, before the result was ready");
    let _ = pending.take();
}

/// The nice value of the calling thread.
fn own_nice() -> i64 {
    let stat = std::fs::read_to_string("/proc/thread-self/stat").expect("the thread's stat");
    let after = stat.rsplit(')').next().expect("the fields after the name");
    after.split_whitespace().nth(16).expect("the nice field").parse().expect("a number")
}

/// The wake runs on the compile thread, so it tells the priority of the compile: nice 10 beside a shell that goes on, and
/// the caller's own when the caller waits for the result.
#[test]
fn the_compile_thread_runs_at_nice_10_unless_it_is_awaited() {
    for (start, expected) in [
        (Pending::start as fn(_, _, _, _) -> Pending, 10),
        (Pending::start_awaited as fn(_, _, _, _) -> Pending, own_nice()),
    ] {
        let program = Arc::new(compile("change-nice", SOURCE));
        let entries = vec![index(&program, "make_adder")];
        let (send, receive) = std::sync::mpsc::channel();
        let wake: Box<dyn Fn() + Send> = Box::new(move || send.send(own_nice()).expect("the test waits"));
        let _ = start(program, entries, JitCache::default(), wake).take();
        assert_eq!(receive.recv().expect("the wake ran"), expected);
    }
}

#[test]
fn a_loop_woken_by_the_thread_sees_ready_at_once() {
    let program = Arc::new(compile("change-wake", SOURCE));
    for _ in 0..200 {
        let (tx, rx) = mpsc::channel::<()>();
        let pending = Pending::start(
            Arc::clone(&program),
            vec![index(&program, "make_adder")],
            JitCache::default(),
            Box::new(move || {
                let _ = tx.send(());
            }),
        );
        rx.recv().expect("the thread wakes the loop");
        assert!(pending.ready(), "ready is true once the wake has run");
        let _ = pending.take();
    }
}

#[test]
fn a_thread_that_cannot_start_gives_an_error_result_at_once() {
    let program = Arc::new(compile("change-nostart", SOURCE));
    let entries = vec![index(&program, "make_adder")];
    // A stack that no mapping can hold: the thread cannot start.
    let pending = spawn(
        program,
        entries,
        JitCache::default(),
        Box::new(|| {}),
        Arc::new(AtomicBool::new(false)),
        usize::MAX / 2,
        false,
    );
    assert!(pending.ready(), "a thread that did not start is ready at once");
    match pending.take().outcome {
        Outcome::Failed(JitError::Panic(panic)) => assert_eq!(panic.code, "E0026", "{}", panic.message),
        other => panic!("expected an error result, got {}", outcome_name(&other)),
    }
}

#[test]
fn a_cache_shared_with_a_compiled_program_is_refused_in_every_build() {
    let program = compile("change-shared", SOURCE);
    let entries = vec![index(&program, "make_adder")];
    let mono = monomorphize_all_lets(&program, &entries);
    let mut cache = JitCache::default();
    let _kept = Compiled::compile_session_with_table(&mono, &mut cache).expect("the program compiles");
    let finished = Pending::start(Arc::new(program), entries, cache, Box::new(|| {})).take();
    match finished.outcome {
        Outcome::Failed(JitError::Panic(panic)) => {
            assert_eq!(panic.code, "E0026");
            assert!(panic.message.contains("a shared cache may not go to a compile on a thread"), "{}", panic.message);
        }
        other => panic!("expected an error result, got {}", outcome_name(&other)),
    }
    assert!(!finished.cache.is_unshared() || finished.cache.live_units() == 0, "the cache comes back");
}

#[test]
fn a_cache_whose_compiled_program_is_gone_is_accepted() {
    let program = Arc::new(compile("change-unshared", SOURCE));
    let entries = vec![index(&program, "make_adder")];
    let mut cache = JitCache::default();
    let kept = Compiled::compile_session_with_table(&monomorphize_all_lets(&program, &entries), &mut cache)
        .expect("the program compiles");
    drop(kept);
    assert!(cache.is_unshared(), "no compiled program shares the cache");
    let _ = Pending::start(program, entries, cache, Box::new(|| {})).take();
}

#[test]
fn monomorphize_all_lets_makes_an_unread_let_that_monomorphize_does_not() {
    let mut program = compile(
        "change-unread",
        "let unused = seven()\nfn seven() 7 end\npub fn make_adder(n: int)\n  fn(x) x + n end\nend\n",
    );
    // The let is named as an embedded package's let (`std/...`, see `is_embedded_let`): only its name is changed.
    let unused = index(&program, "unused");
    program.functions[unused].name = "std/change.unused".to_string();
    let entries = vec![index(&program, "make_adder")];
    let plain = monomorphize(&program, &entries);
    assert!(plain.inits.is_empty(), "monomorphize makes no initializer that nothing reads");
    let all = monomorphize_all_lets(&program, &entries);
    assert_eq!(all.inits.len(), 1, "monomorphize_all_lets makes the initializer of the unread let");
}

// Step 3 (#277, A3): a running session changes to compiled code, and the program goes on with the same results.

use crate::change_session;
use kachel_ir::{ChangeError, Clock, FnId, PendingChange, Runtime, ROOT_OWNER};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Runs `uses` (functions without parameters) in a session of `source`. With `change`, the session is changed to compiled
/// code after its initializers ran: the program is compiled on a thread, with the entries `uses`, and the change takes
/// place before the first use. Returns the results of the uses and the live objects of the thread at the end.
fn run(name: &str, source: &str, uses: &[&str], change: bool) -> (Vec<String>, usize) {
    let program = Arc::new(compile(name, source));
    let entries: Vec<FnId> = uses.iter().map(|u| index(&program, u)).collect();
    kachel_rt::closures::track(change);
    let mut out = Vec::new();
    let mut results = Vec::new();
    {
        let mut runtime = Runtime::new(&program, &mut out, Clock::Real).expect("a runtime");
        if change {
            let pending = Pending::start(Arc::clone(&program), entries, JitCache::default(), Box::new(|| {}));
            let compiled = match pending.take().outcome {
                Outcome::Compiled(compiled) => compiled,
                other => panic!("the program compiles, got {}", outcome_name(&other)),
            };
            if let Err(error) = change_session(runtime.session(), compiled) {
                panic!("the change is made: {error:?}");
            }
        }
        for u in uses {
            let value = runtime.session().call(ROOT_OWNER, index(&program, u), Vec::new()).expect("the use runs");
            results.push(runtime.session().show(&value));
        }
        runtime.session().flush_output();
    }
    (results, kachel_rt::live_objects())
}

/// The uses give the same results after the change as on the interpreter alone, and no live object is left.
fn same_after_change(name: &str, source: &str, uses: &[&str]) {
    let (baseline, _) = run(name, source, uses, false);
    let (changed, live) = run(name, source, uses, true);
    assert_eq!(changed, baseline, "the uses after the change match the interpreter");
    assert_eq!(live, 0, "no live object is left after the change");
}

#[test]
fn a_state_with_a_closure_goes_on_after_the_change() {
    same_after_change(
        "change-state",
        "fn make_adder(n: int)\n  fn(x) x + n end\nend\nlet adder = make_adder(40)\npub fn use_adder() int\n  adder(2)\nend\n",
        &["use_adder"],
    );
}

#[test]
fn closures_in_an_array_and_a_record_go_on_after_the_change() {
    same_after_change(
        "change-array-record",
        "let fs = [fn(x) x + 1 end, fn(x) x * 2 end]\nlet rec = {f = fn(x) x - 1 end, k = 5}\npub fn use_all() int\n  let g = fs[0]\n  g(1) + fs[1](2) + rec.f(10) + rec.k\nend\n",
        &["use_all"],
    );
}

#[test]
fn closures_in_an_enum_payload_go_on_after_the_change() {
    same_after_change(
        "change-enum",
        "enum Holder[a]\n  Wrap(a)\n  Nothing\nend\nlet h = Wrap(fn(x) x * 3 end)\npub fn use_holder() int\n  match h\n    Wrap(f) => f(5)\n    Nothing => 0\n  end\nend\n",
        &["use_holder"],
    );
}

#[test]
fn a_closure_of_a_polymorphic_function_at_two_types_goes_on_after_the_change() {
    same_after_change(
        "change-poly",
        "fn wrap(x)\n  fn() x end\nend\nlet w1 = wrap(7)\nlet w2 = wrap(\"s\")\npub fn use_wrap()\n  \"{w1()} {w2()}\"\nend\n",
        &["use_wrap"],
    );
}

#[test]
fn a_refused_change_names_the_function_and_the_session_goes_on() {
    let source = "fn make_adder(n: int)\n  fn(x) x + n end\nend\nlet adder = make_adder(40)\npub fn use_adder() int\n  adder(2)\nend\n";
    let program = Arc::new(compile("change-refused", source));
    let entries = vec![index(&program, "use_adder")];
    kachel_rt::closures::track(true);
    let mut out = Vec::new();
    let mut runtime = Runtime::new(&program, &mut out, Clock::Real).expect("a runtime");
    let mut compiled =
        match Pending::start(Arc::clone(&program), entries, JitCache::default(), Box::new(|| {})).take().outcome {
            Outcome::Compiled(compiled) => compiled,
            other => panic!("the program compiles, got {}", outcome_name(&other)),
        };
    // Test-only: the table lacks the lambda of `make_adder`, so the live closure has no counterpart.
    compiled.closure_table.retain(|e| !matches!(&e.key, EntryKey::Instance { lambda: true, .. }));
    let refused = match change_session(runtime.session(), compiled) {
        Err(ChangeError::Refused(unmatched)) => unmatched,
        other => panic!("the change is refused, got {other:?}"),
    };
    assert_eq!(refused.function, "<lambda>", "the function of the closure is named: the lambda of make_adder");
    assert!(refused.file.ends_with("main.kl"), "the file is named: {}", refused.file);
    assert!(refused.line >= 1, "the line is named: {}", refused.line);
    let value = runtime.session().call(ROOT_OWNER, index(&program, "use_adder"), Vec::new()).expect("the use runs");
    assert_eq!(runtime.session().show(&value), "42", "the interpreter goes on");
}

#[test]
fn a_second_compile_with_the_returned_cache_compiles_no_instance() {
    let program = Arc::new(compile("change-second", SOURCE));
    let entries = vec![index(&program, "make_adder")];
    let first = Pending::start(Arc::clone(&program), entries.clone(), JitCache::default(), Box::new(|| {})).take();
    let mut cache = first.cache;
    let mono = monomorphize_all_lets(&program, &entries);
    let again = Compiled::compile_session_with_table(&mono, &mut cache).expect("the program compiles again");
    assert_eq!(again.compiled_instances(), 0, "the cache has every instance");
}

// Step 4 (#277, A4): the component instances and the closures of a change, with the interpreter as the reference.

use kachel_ir::{element_or_region, owned_int, owned_record, owned_signal, ElementKind, ElementOrRegion, Program};
use kachel_ui::{Facts, Node, Tree};

/// Components that render components. `Inner` is used at two types, so two instances of it exist; `Other` is a third
/// component, so that the instance numbers of the interpreter and of the compiled program collide.
const NESTED_SOURCE: &str = "\
let held = Inner { value = 1 }
component Inner({value})
  Text { text = \"{value}\" }
end
component Other({value})
  Text { text = \"other {value}\" }
end
component Outer()
  Column { gap = 4px,
    Inner { value = 3 },
    Inner { value = \"x\" },
    Other { value = 3 },
  }
end
pub fn get_held()
  held
end
";

/// The entries of a session of `NESTED_SOURCE`: the components, and the function that gives the held element.
fn nested_entries(program: &Program) -> Vec<FnId> {
    let mut entries: Vec<FnId> = program.components.iter().map(|c| c.function).collect();
    entries.push(index(program, "get_held"));
    entries
}

/// The kinds and texts of the nodes of a tree, one line each, indented by depth.
fn tree_lines(node: &Node, facts: &Facts, depth: usize, out: &mut String) {
    let text = facts
        .prop(&node.ident, "text")
        .map(|v| kachel_rt::value_ops::show(v.info().ty(), v.words()))
        .unwrap_or_default();
    out.push_str(&format!("{:indent$}{:?} {text}\n", "", node.data.kind, indent = depth * 2));
    for child in &node.children {
        tree_lines(child, facts, depth + 1, out);
    }
}

/// The tree of the component `root`, as text.
fn tree_of<'a>(runtime: &mut Runtime<'a>, program: &'a Program, root: &str) -> String {
    tree_with(runtime, program, root, Vec::new())
}

/// The tree of the component `root` with the props `given`, as text.
fn tree_with<'a>(
    runtime: &mut Runtime<'a>,
    program: &'a Program,
    root: &str,
    given: Vec<(Arc<str>, Option<kachel_ir::Owned>)>,
) -> String {
    let component = program.components.iter().find(|c| c.name == root).expect("the root component exists");
    let mut tree = Tree::new(runtime, program);
    tree.build_root(component, given);
    let mut out = String::new();
    let (node, facts) = tree.snapshot();
    tree_lines(&node, &facts, 0, &mut out);
    out
}

/// The tree of `Outer` (a root without props), built after the change to compiled code (or on the interpreter alone), and the live objects after it.
fn nested_tree(change: bool) -> (String, usize) {
    let program = Arc::new(compile("change-nested", NESTED_SOURCE));
    kachel_rt::closures::track(change);
    let mut out = Vec::new();
    let text = {
        let mut runtime = Runtime::new(&program, &mut out, Clock::Real).expect("a runtime");
        if change {
            let entries = nested_entries(&program);
            let compiled = match Pending::start(Arc::clone(&program), entries, JitCache::default(), Box::new(|| {}))
                .take()
                .outcome
            {
                Outcome::Compiled(compiled) => compiled,
                other => panic!("the program compiles, got {}", outcome_name(&other)),
            };
            if let Err(error) = change_session(runtime.session(), compiled) {
                panic!("the change is made: {error:?}");
            }
        }
        tree_of(&mut runtime, &program, "Outer")
    };
    (text, kachel_rt::live_objects())
}

#[test]
fn a_component_that_renders_components_goes_on_after_the_change() {
    let (baseline, _) = nested_tree(false);
    assert!(baseline.contains("other 3") && baseline.contains("x"), "the interpreter renders the tree: {baseline}");
    let (changed, live) = nested_tree(true);
    assert_eq!(changed, baseline, "the tree after the change is the tree of the interpreter");
    assert_eq!(live, 0, "no live object is left after the change");
}

#[test]
fn an_element_made_before_the_change_is_called_after_it() {
    let program = Arc::new(compile("change-held", NESTED_SOURCE));
    kachel_rt::closures::track(true);
    let mut out = Vec::new();
    {
        let mut runtime = Runtime::new(&program, &mut out, Clock::Real).expect("a runtime");
        let entries = nested_entries(&program);
        let compiled =
            match Pending::start(Arc::clone(&program), entries, JitCache::default(), Box::new(|| {})).take().outcome {
                Outcome::Compiled(compiled) => compiled,
                other => panic!("the program compiles, got {}", outcome_name(&other)),
            };
        if let Err(error) = change_session(runtime.session(), compiled) {
            panic!("the change is made: {error:?}");
        }
        // `held` was made by the interpreter, in the initializers, before the change.
        let held = runtime.session().call(ROOT_OWNER, index(&program, "get_held"), Vec::new()).expect("get_held runs");
        let ElementOrRegion::Element(element) = element_or_region(&held) else { panic!("held is an element") };
        let ElementKind::ComponentInstance { function, instance } = element.kind else {
            panic!("held is a use of a generic component, found {:?}", element.kind)
        };
        let cell = runtime.session().new_cell(owned_int(1));
        let arg = owned_record(vec![(Arc::from("value"), owned_signal(cell))]);
        let body = runtime
            .session()
            .call_component(ROOT_OWNER, function, Some(instance), vec![arg])
            .expect("the held element's component runs after the change");
        let ElementOrRegion::Element(body) = element_or_region(&body) else { panic!("the body is an element") };
        assert!(matches!(body.kind, ElementKind::Text), "Inner renders a Text, found {:?}", body.kind);
    }
    assert_eq!(kachel_rt::live_objects(), 0, "no live object is left");
}

/// A top-level let that compiled code never reads has no words in the layout of the globals: the change releases its value,
/// and this closure is the only thing that owns it (the closure is rewritten to the compiled code, then released).
#[test]
fn a_closure_held_only_by_a_global_that_compiled_code_drops_goes_on_after_the_change() {
    same_after_change(
        "change-dropped-global",
        "fn make_adder(n: int)\n  fn(x) x + n end\nend\nlet adder = make_adder(40)\npub fn value() int\n  2\nend\n",
        &["value"],
    );
}

#[test]
fn a_built_in_held_as_a_value_goes_on_after_the_change() {
    same_after_change(
        "change-builtin",
        "let check = assert\npub fn use_check() int\n  check(true)\n  2\nend\n",
        &["use_check"],
    );
}

/// A generic component that is used as the root of the tree and has no use site.
const GENERIC_ROOT_SOURCE: &str = "\
component Outer({value})
  Text { text = \"root\" }
end
pub fn ping()
  1
end
";

/// The compiled program has no instance of such a root, so its live bindings refuse the change.
#[test]
fn a_generic_root_component_refuses_the_change_and_goes_on() {
    let program = Arc::new(compile("change-generic-root", GENERIC_ROOT_SOURCE));
    kachel_rt::closures::track(true);
    let mut out = Vec::new();
    let mut runtime = Runtime::new(&program, &mut out, Clock::Real).expect("a runtime");
    let tree = tree_with(&mut runtime, &program, "Outer", vec![(Arc::from("value"), Some(owned_int(7)))]);
    assert!(tree.contains("root"), "the interpreter renders the root: {tree}");
    let entries = vec![index(&program, "ping")];
    let compiled =
        match Pending::start(Arc::clone(&program), entries, JitCache::default(), Box::new(|| {})).take().outcome {
            Outcome::Compiled(compiled) => compiled,
            other => panic!("the program compiles, got {}", outcome_name(&other)),
        };
    // A generic component without a use site has no compiled instance, as with `--backend jit`; its live bindings say so.
    match change_session(runtime.session(), compiled) {
        Err(ChangeError::Refused(unmatched)) => {
            assert_eq!((unmatched.file.as_str(), unmatched.line), ("main.kl", 2), "it names the place: {unmatched:?}");
        }
        other => panic!("the change is refused, got {other:?}"),
    }
    let again = tree_with(&mut runtime, &program, "Outer", vec![(Arc::from("value"), Some(owned_int(7)))]);
    assert_eq!(again, tree, "the interpreter goes on");
}

#[test]
fn closures_as_values_of_a_map_go_on_after_the_change() {
    same_after_change(
        "change-map",
        "import \"std/map\"\nlet table = map.from([(\"b\", fn(x) x * 5 end)])\npub fn use_map() int\n  let f = map.get_or(table, \"b\", fn(x) 0 end)\n  f(4)\nend\n",
        &["use_map"],
    );
}

#[test]
fn a_derived_closure_goes_on_after_the_change() {
    same_after_change(
        "change-derived",
        "fn make_adder(n: int)\n  fn(x) x + n end\nend\npub state base = 3\npub derived add = make_adder(base)\npub fn bump() base = base + 1 end\npub fn use_derived() int\n  bump()\n  add(2)\nend\n",
        &["use_derived"],
    );
}

/// A timer started before the change fires after it, once per tick. `tick` re-arms itself every 10 ms and counts its ticks;
/// `start` runs before the change, and the clock is fake, so the ticks are at 0 (by `start`), 10, 20, 30, ...
#[test]
fn a_timer_started_before_the_change_fires_once_per_tick_after_it() {
    let source = "import \"std/time\"\npub state ticks = 0\nfn tick(n: int)\n  ticks = ticks + 1\n  time.after(10ms, fn() tick(n + 1) end)\nend\npub fn start()\n  tick(0)\nend\npub fn count() int\n  ticks\nend\n";
    let program = Arc::new(compile("change-timer", source));
    let (start, count, tick) = (index(&program, "start"), index(&program, "count"), index(&program, "tick"));
    kachel_rt::closures::track(true);
    let mut out = Vec::new();
    {
        let fake = Clock::Fake(kachel_ir::Fake { start: 0, until: 1_000_000, zone: None });
        let mut runtime = Runtime::new(&program, &mut out, fake).expect("a runtime");
        runtime.session().call(ROOT_OWNER, start, Vec::new()).expect("start runs");
        runtime.advance(25).expect("the clock moves");
        let read = |runtime: &mut Runtime<'_>| {
            let value = runtime.session().call(ROOT_OWNER, count, Vec::new()).expect("count runs");
            runtime.session().show(&value)
        };
        assert_eq!(read(&mut runtime), "3", "the ticks at 0, 10 and 20 ran before the change");
        let compiled =
            match Pending::start(Arc::clone(&program), vec![start, count, tick], JitCache::default(), Box::new(|| {}))
                .take()
                .outcome
            {
                Outcome::Compiled(compiled) => compiled,
                other => panic!("the program compiles, got {}", outcome_name(&other)),
            };
        if let Err(error) = change_session(runtime.session(), compiled) {
            panic!("the change is made: {error:?}");
        }
        runtime.advance(10).expect("the clock moves");
        assert_eq!(read(&mut runtime), "4", "the tick at 30 ran once, after the change");
        runtime.advance(20).expect("the clock moves");
        assert_eq!(read(&mut runtime), "6", "the ticks at 40 and 50 ran once each, after the change");
    }
    assert_eq!(kachel_rt::live_objects(), 0, "no live object is left after the change");
}

/// The change applied by the event loop (A5): the compile runs on a thread, its wake ends the loop's wait, and the loop
/// applies the change when the compile is ready. The ticks run before and after the change, each one once.
#[test]
fn a_change_applied_by_the_loop_keeps_a_running_timer_going() {
    let source = "import \"std/time\"\npub state ticks = 0\npub state latest = 0\nfn tick(n: int)\n  ticks = ticks + 1\n  latest = n\n  time.after(10ms, fn() tick(n + 1) end)\nend\npub fn start()\n  tick(0)\nend\npub fn count() int\n  ticks\nend\npub fn last_tick() int\n  latest\nend\n";
    let program = Arc::new(compile("change-loop", source));
    let entries: Vec<FnId> = ["start", "count", "last_tick", "tick"].iter().map(|n| index(&program, n)).collect();
    kachel_rt::closures::track(true);
    let mut out = Vec::new();
    {
        let mut runtime = Runtime::new(&program, &mut out, Clock::Real).expect("a runtime");
        runtime.session().call(ROOT_OWNER, index(&program, "start"), Vec::new()).expect("start runs");
        let wake = runtime.change_waker().expect("the waker is made");
        let slot: Rc<RefCell<Option<Pending>>> = Rc::new(RefCell::new(Some(Pending::start(
            Arc::clone(&program),
            entries,
            JitCache::default(),
            Box::new(wake),
        ))));
        let ready_slot = Rc::clone(&slot);
        let apply_slot = Rc::clone(&slot);
        let applied = Rc::new(Cell::new(false));
        let applied_flag = Rc::clone(&applied);
        runtime.set_change(PendingChange {
            ready: Box::new(move || ready_slot.borrow().as_ref().is_some_and(|p| p.ready())),
            apply: Box::new(move |session| {
                let pending = apply_slot.borrow_mut().take().expect("the change is applied once");
                let compiled = match pending.take().outcome {
                    Outcome::Compiled(compiled) => compiled,
                    other => panic!("the program compiles, got {}", outcome_name(&other)),
                };
                if let Err(error) = change_session(session, compiled) {
                    panic!("the change is made: {error:?}");
                }
                applied_flag.set(true);
            }),
        });
        let read = |runtime: &mut Runtime<'_>, name: &str| {
            let value = runtime.session().call(ROOT_OWNER, index(&program, name), Vec::new()).expect("the read runs");
            runtime.session().show(&value).parse::<i64>().expect("an int")
        };
        let deadline = Instant::now() + Duration::from_secs(30);
        while !applied.get() {
            assert!(Instant::now() < deadline, "the loop applies the change");
            assert!(runtime.step(), "the timer keeps the loop running");
        }
        let at_change = read(&mut runtime, "count");
        assert!(at_change >= 1, "the ticks before the change ran in the interpreter: {at_change}");
        while read(&mut runtime, "count") < at_change + 3 {
            assert!(Instant::now() < deadline, "the ticks go on after the change");
            assert!(runtime.step(), "the timer keeps the loop running");
        }
        let ticks = read(&mut runtime, "count");
        assert_eq!(
            read(&mut runtime, "last_tick"),
            ticks - 1,
            "each tick ran once: the last one is the count minus one"
        );
    }
    assert_eq!(kachel_rt::live_objects(), 0, "no live object is left after the change");
}

/// A reload compiles only what the edit changes: a compilation whose code comes from the cache still lists the closure
/// entries of that code, so a change after the reload finds every live closure (ADR 0110, #282, point 1). Here the second
/// compile has no instance to compile, and the lambda of `make_adder` is in its table.
#[test]
fn a_compile_with_cached_code_lists_the_closures_of_that_code() {
    let program = compile("change-cached-table", SOURCE);
    let mono = monomorphize(&program, &[index(&program, "make_adder")]);
    let mut cache = JitCache::default();
    Compiled::compile_session_with(&mono, &mut cache).expect("the program compiles");
    let again = Compiled::compile_session_with_table(&mono, &mut cache).expect("the program compiles again");
    let lambdas: Vec<_> =
        again.closure_table().iter().filter(|e| matches!(e.key, EntryKey::Instance { lambda: true, .. })).collect();
    assert_eq!(lambdas.len(), 1, "the lambda of make_adder has its entry although its code is cached");
    assert_eq!(lambdas[0].env.len(), 1, "the entry has the environment of the lambda: n");
}

/// A new function in the program moves the numbers of the functions behind it, and the lambdas are behind all of them. The
/// entry of a cached lambda names the lambda by its number in the program that is compiled now (#314): an old number would
/// name nothing, or another function whose closures would then get the wrong code.
#[test]
fn the_entry_of_a_cached_closure_names_its_function_in_the_new_program() {
    let old = compile("change-cached-shift-old", SOURCE);
    let new = compile("change-cached-shift-new", &format!("{SOURCE}\nfn one_more(): int\n  1\nend\n"));
    let lambda_of = |table: &[ClosureEntry]| {
        let found: Vec<_> = table
            .iter()
            .filter_map(|e| match e.key {
                EntryKey::Instance { function, lambda: true, .. } => Some(function),
                _ => None,
            })
            .collect();
        assert_eq!(found.len(), 1, "one lambda, the one of make_adder");
        found[0]
    };
    let mut cache = JitCache::default();
    let mono = monomorphize(&old, &[index(&old, "make_adder")]);
    let first = Compiled::compile_session_with_table(&mono, &mut cache).expect("the old program compiles");
    let mono = monomorphize(&new, &[index(&new, "make_adder")]);
    let cached = Compiled::compile_session_with_table(&mono, &mut cache).expect("the new program compiles");
    assert_eq!(cached.compiled_instances(), 0, "all code comes from the cache");
    let fresh =
        Compiled::compile_session_with_table(&mono, &mut JitCache::default()).expect("it compiles without the cache");
    assert_ne!(lambda_of(first.closure_table()), lambda_of(fresh.closure_table()), "the new function moves the lambda");
    assert_eq!(lambda_of(cached.closure_table()), lambda_of(fresh.closure_table()), "the entry has the new number");
}

/// The offers of `kachel/calls` (ADR 0111, #283) in `main`: every kind of parameter and result, and a panic.
const OFFER_SRC: &str = r#"import "kachel/calls"

pub fn main()
  calls.offer("kachel", "zero", fn() 42 end)
  calls.offer("kachel", "one", fn(s: string) "hi " .. s end)
  calls.offer("kachel", "three", fn(a: int, b: float, c: bool) a end)
  calls.offer("kachel", "nothing", fn(n: int) print(n) end)
  calls.offer("kachel", "float", fn(x: float) x end)
  calls.offer("kachel", "bool", fn(b: bool) not b end)
  calls.offer("kachel", "res", fn(n: int) if n > 0 then Ok(n) else Err("negative") end end)
  calls.offer("kachel", "divide", fn(n: int) 10 / n end)
end
"#;

/// The answers of the offers of `OFFER_SRC` after `main` ran: the interpreter's, or those after the change to compiled
/// code. Returns the answers and the live objects left after the run.
fn offer_answers(name: &str, change: bool) -> (Vec<Result<String, String>>, usize) {
    let program = Arc::new(compile(name, OFFER_SRC));
    let main = program.main.expect("main");
    kachel_rt::closures::track(change);
    let mut out = Vec::new();
    let mut answers = Vec::new();
    {
        let mut runtime = Runtime::new(&program, &mut out, Clock::Real).expect("a runtime");
        runtime.start_main(main).expect("main returns");
        if change {
            let pending = Pending::start(Arc::clone(&program), vec![main], JitCache::default(), Box::new(|| {}));
            let compiled = match pending.take().outcome {
                Outcome::Compiled(compiled) => compiled,
                other => panic!("the program compiles, got {}", outcome_name(&other)),
            };
            if let Err(error) = change_session(runtime.session(), compiled) {
                panic!("the change is made: {error:?}");
            }
        }
        let calls = [
            ("zero", "[]"),
            ("one", "\"Ana\""),
            ("three", "[7,2.5,true]"),
            ("nothing", "3"),
            ("float", "2.5"),
            ("bool", "false"),
            ("res", "5"),
            ("res", "-1"),
            ("divide", "0"),
            ("divide", "5"),
        ];
        for (name, args) in calls {
            let index = runtime.offers().iter().position(|o| o.name == name).expect("the function is offered");
            let answer = runtime.run_offer(index, args).expect("the offer exists");
            answers.push(answer.map_err(|panic| panic.message));
        }
        runtime.session().flush_output();
    }
    (answers, kachel_rt::live_objects())
}

#[test]
fn offers_answer_the_same_after_the_change_to_compiled_code() {
    let (baseline, _) = offer_answers("offers-interp", false);
    let (changed, live) = offer_answers("offers-jit", true);
    assert_eq!(changed, baseline, "the offers after the change answer as on the interpreter");
    assert_eq!(changed[0], Ok("42".to_string()), "the change keeps the answers");
    assert!(changed[8].is_err(), "a panic in the compiled code is an error of the answer");
    assert_eq!(live, 0, "no live object is left after the offers are gone");
}
