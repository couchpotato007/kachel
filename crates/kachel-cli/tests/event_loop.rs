//! The event loop with the sources of a shell (SPEC 9.1, ADR 0025): a source is owned by the component that opened it,
//! and when that component is destroyed its timer is removed with it.

use std::fs;
use std::path::PathBuf;

use kachel_ir::{Clock, Fake, Runtime};
use kachel_sema::{analyze, Arg};
use kachel_ui::Tree;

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
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("event_loop_sources");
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
    let mut runtime = Runtime::new(&program, &mut out, clock).expect("a runtime");
    let mut tree = Tree::new(runtime.session(), &program);
    tree.build_root(host, Vec::new());
    assert_eq!(tree.pending_timers(), 1, "the source of Ticker has its timer");

    tree.set_state("Host", "shown", "false").expect("the state is set");
    assert_eq!(tree.pending_timers(), 0, "destroying Ticker removed its timer");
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
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("event_loop_procs");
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
    let mut runtime = Runtime::new(&program, &mut out, clock).expect("a runtime");
    let mut tree = Tree::new(runtime.session(), &program);
    tree.build_root(host, Vec::new());
    assert_eq!(tree.open_procs(), 1, "the source of Watcher has its process");

    tree.set_state("Host", "shown", "false").expect("the state is set");
    assert_eq!(tree.open_procs(), 0, "destroying Watcher released its process");
}
