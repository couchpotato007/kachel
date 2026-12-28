//! The change of a running shell to compiled code (ADR 0110, #277): the closure table of a compilation, the change, and the
//! compile on a thread.

use crate::session_tests::{compile, index};
use crate::{Compiled, EntryKey, JitCache};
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

#[test]
fn the_compile_thread_runs_at_nice_10() {
    let nice = std::thread::spawn(|| {
        crate::pending::lower_priority();
        let stat = std::fs::read_to_string("/proc/thread-self/stat").expect("the thread's stat");
        let after = stat.rsplit(')').next().expect("the fields after the name");
        after.split_whitespace().nth(16).expect("the nice field").parse::<i64>().expect("a number")
    })
    .join()
    .expect("the thread finishes");
    assert_eq!(nice, 10);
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
    );
    assert!(pending.ready(), "a thread that did not start is ready at once");
    match pending.take().outcome {
        Outcome::Failed(JitError::Panic(panic)) => assert_eq!(panic.code, "E0026", "{}", panic.message),
        other => panic!("expected an error result, got {}", outcome_name(&other)),
    }
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "a shared cache may not go to a compile on a thread")]
fn a_cache_shared_with_a_compiled_program_is_refused() {
    let program = compile("change-shared", SOURCE);
    let entries = vec![index(&program, "make_adder")];
    let mono = monomorphize_all_lets(&program, &entries);
    let mut cache = JitCache::default();
    let _kept = Compiled::compile_session_with_table(&mono, &mut cache).expect("the program compiles");
    let _ = Pending::start(Arc::new(program), entries, cache, Box::new(|| {}));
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
