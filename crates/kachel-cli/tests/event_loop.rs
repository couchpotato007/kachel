//! The event loop with the sources of a shell (SPEC 9.1, ADR 0025): a source is owned by the component that opened it,
//! and when that component is destroyed its timer is removed with it. Each test runs on both backends (ADR 0049).

// The backend flag is used by the CLI tests only.
#[allow(dead_code)]
mod common;

use std::fs;
use std::path::PathBuf;

use common::BACKENDS;
use kachel_ir::{Clock, Fake, FnId, Program, Runtime};
use kachel_jit::{Compiled, JitEvaluator};
use kachel_sema::{analyze, Arg};
use kachel_ui::Tree;

/// A runtime of `program` on `backend` (`interp` or `jit`), whose output goes to `out`. The JIT runs the components of the
/// program as the session does (ADR 0049): their entries are compiled, and the session runs on them.
fn runtime_on<'a>(backend: &str, program: &'a Program, out: &'a mut Vec<u8>, clock: Clock) -> Runtime<'a> {
    match backend {
        "interp" => Runtime::new(program, out, clock).expect("a runtime"),
        "jit" => {
            let entries: Vec<FnId> = program.components.iter().map(|component| component.function).collect();
            let mono = kachel_ir::monomorphize(program, &entries);
            let compiled = Compiled::compile_session(&mono).expect("the components compile on the JIT");
            Runtime::with_evaluator(program, clock, None, move |state| Box::new(JitEvaluator::new(compiled, program, out, state)))
                .expect("a runtime")
        }
        other => panic!("there is no backend {other}"),
    }
}

const PROGRAM: &str = r#"import "std/time"

component Ticker()
  Text { text = time.format(time.now(1s), "%S") }
end

component Host()
  state shown = true
  Column {
    if shown then
      Ticker {},
    end,
  }
end
"#;

#[test]
fn a_destroyed_component_takes_its_source_and_timer_with_it() {
    for backend in BACKENDS {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("event_loop_sources_{backend}"));
        fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("main.kl");
        fs::write(&file, PROGRAM).expect("the program is written");
        let analysis = analyze(&[Arg {
            display: "main.kl".into(),
            path: file,
        }])
        .expect("the program is read");
        assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
        let program = kachel_ir::lower(&analysis);
        let host = program
            .components
            .iter()
            .find(|c| c.name == "Host")
            .expect("the program has Host");

        let clock = Clock::Fake(Fake {
            start: 0,
            until: 60_000,
            zone: None,
        });
        let mut out = Vec::new();
        let mut runtime = runtime_on(backend, &program, &mut out, clock);
        let mut tree = Tree::new(&mut runtime, &program);
        tree.build_root(host, Vec::new());
        assert_eq!(tree.pending_timers(), 1, "{backend}: the source of Ticker has its timer");

        tree.set_state("Host", "shown", "false").expect("the state is set");
        assert_eq!(tree.pending_timers(), 0, "{backend}: destroying Ticker removed its timer");
    }
}

const LINES_PROGRAM: &str = r#"import "std/proc"

let command = ["sleep", "30"]

component Watcher()
  Text { text = "{len(proc.lines(command, proc.defaults, 1))}" }
end

component Host()
  state shown = true
  Column {
    if shown then
      Watcher {},
    end,
  }
end
"#;

#[test]
fn a_destroyed_component_kills_the_process_of_its_lines_source() {
    for backend in BACKENDS {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("event_loop_procs_{backend}"));
        fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("main.kl");
        fs::write(&file, LINES_PROGRAM).expect("the program is written");
        let analysis = analyze(&[Arg {
            display: "main.kl".into(),
            path: file,
        }])
        .expect("the program is read");
        assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
        let program = kachel_ir::lower(&analysis);
        let host = program
            .components
            .iter()
            .find(|c| c.name == "Host")
            .expect("the program has Host");

        let clock = Clock::Fake(Fake {
            start: 0,
            until: 60_000,
            zone: None,
        });
        let mut out = Vec::new();
        let mut runtime = runtime_on(backend, &program, &mut out, clock);
        let mut tree = Tree::new(&mut runtime, &program);
        tree.build_root(host, Vec::new());
        assert_eq!(tree.open_procs(), 1, "{backend}: the source of Watcher has its process");

        tree.set_state("Host", "shown", "false").expect("the state is set");
        assert_eq!(tree.open_procs(), 0, "{backend}: destroying Watcher released its process");
    }
}
