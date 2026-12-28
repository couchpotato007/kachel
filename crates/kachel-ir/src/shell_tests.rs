//! Unit tests of `Program::is_shell` (ADR 0110, #277): a program is a shell when it has a component, or when an element is
//! built in a function that is reached from `main` or from an initializer. A plain script with a timer is no shell.

use crate::{lower, Program};
use kachel_sema::{analyze, Arg};

/// Checks `src` and lowers it. `tag` names the temporary directory, so tests that run in parallel do not share a file.
fn compile(tag: &str, src: &str) -> Program {
    let dir = std::env::temp_dir().join(format!("kachel-shell-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    std::fs::write(&file, src).expect("the program is written");
    let analysis = analyze(&[Arg { display: "main.kl".into(), path: file }]).expect("the program is read");
    assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
    lower(&analysis)
}

#[test]
fn a_program_with_a_component_is_a_shell() {
    let program = compile(
        "component",
        "\
import \"kachel/shell\"

component Bar()
  Text { id = \"bar\", text = \"hi\" }
end

pub fn main()
  print(1)
end
",
    );
    assert!(program.is_shell());
}

#[test]
fn an_element_built_in_main_makes_a_shell() {
    let program = compile(
        "inline",
        "\
import \"kachel/shell\"

pub fn main()
  shell.bar({output = \"HEADLESS-1\", anchor = Top, height = 30px}, Text { id = \"bar\", text = \"hi\" })
end
",
    );
    assert!(program.components.is_empty());
    assert!(program.is_shell());
}

#[test]
fn an_element_built_in_a_helper_called_by_main_makes_a_shell() {
    let program = compile(
        "helper",
        "\
import \"kachel/shell\"

fn bar(): Element
  Text { id = \"bar\", text = \"hi\" }
end

pub fn main()
  shell.bar({output = \"HEADLESS-1\", anchor = Top, height = 30px}, bar())
end
",
    );
    assert!(program.components.is_empty());
    assert!(program.is_shell());
}

#[test]
fn an_element_in_an_unreached_function_is_no_shell() {
    let program = compile(
        "unreached",
        "\
import \"kachel/shell\"

fn unused(): Element
  Text { id = \"bar\", text = \"hi\" }
end

pub fn main()
  print(1)
end
",
    );
    assert!(program.components.is_empty());
    assert!(!program.is_shell());
}

#[test]
fn a_script_with_a_timer_is_no_shell() {
    let program = compile(
        "timer",
        "\
import \"std/time\"

fn tick()
  print(2)
end

pub fn main()
  print(1)
  time.after(100ms, fn() tick() end)
end
",
    );
    assert!(program.components.is_empty());
    assert!(!program.is_shell());
}
