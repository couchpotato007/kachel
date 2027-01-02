//! Unit tests of the tail-position marking of the lowering (SPEC 7): every call of a Kachel function records whether it is
//! in tail position. The calls are listed in source order (a call before the calls it contains), with their flags.

use crate::mono::children;
use crate::{lower, lower_for_run, Expr, ExprKind, FnId, Program};
use kachel_sema::{analyze, Analysis, Arg};

const SRC: &str = r#"fn helper(n)
  n
end

fn opt(n)
  if n > 0 then Some(n) else None end
end

fn direct(n)
  helper(n)
end

fn branches(n)
  if n > 0 then helper(n) else helper(0) end
end

fn matched(n)
  match n
    0 => helper(1)
    _ => helper(2)
  end
end

fn blocks(n)
  let a = helper(n)
  helper(a)
end

fn statements(n)
  helper(n)
  helper(n)
end

fn returns(n)
  while n > 0 do
    return helper(n)
  end
  helper(0)
end

fn loops(n)
  var i = 0
  while i < n do
    helper(i)
    i = i + 1
  end
  0
end

fn condition(n)
  if helper(n) > 0 then 1 else 2 end
end

fn operand(n)
  helper(n) + 1
end

fn argument(n)
  helper(helper(n))
end

fn piped(n)
  n |> helper()
end

fn lambdas(n)
  let f = fn(k) helper(k) end
  f(n)
end

fn tries(x)
  Some(try opt(x))
end

let top = helper(1)

pub fn main()
  print(direct(1))
end
"#;

fn compile(tag: &str) -> Program {
    compile_src(tag, SRC)
}

fn compile_src(tag: &str, src: &str) -> Program {
    lower(&analysed(tag, src))
}

fn analysed(tag: &str, src: &str) -> Analysis {
    let dir = std::env::temp_dir().join({
        // One directory per call: the tests run in parallel.
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        format!("kachel-lower-tail-{}-{n}", std::process::id())
    });
    std::fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join(format!("{tag}.kl"));
    std::fs::write(&file, src).expect("the program is written");
    let analysis = analyze(&[Arg { display: format!("{tag}.kl"), path: file }]).expect("the program is read");
    assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
    analysis
}

/// Walks `e` in source order and records every call of a Kachel function: its callee's name and its tail flag. A
/// lambda's body is reached through the lambda, where it is written.
fn walk(program: &Program, e: &Expr, out: &mut Vec<(String, bool)>) {
    if let ExprKind::Call { callee, tail, .. } = &e.kind {
        if let ExprKind::Function(id) = &callee.kind {
            out.push((program.functions[*id].name.clone(), *tail));
        }
    }
    if let ExprKind::Lambda { func, .. } = &e.kind {
        walk(program, &program.functions[*func].body, out);
    }
    for child in children(e) {
        walk(program, child, out);
    }
}

/// The calls of the function `name` with their tail flags.
fn calls(program: &Program, name: &str) -> Vec<(String, bool)> {
    let function = program
        .functions
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("the program has the function {name}"));
    let mut out = Vec::new();
    walk(program, &function.body, &mut out);
    out
}

fn expect(calls: &[(&str, bool)]) -> Vec<(String, bool)> {
    calls.iter().map(|(name, tail)| (name.to_string(), *tail)).collect()
}

#[test]
fn a_function_body_and_the_tails_of_if_match_and_block_are_tail_positions() {
    let program = compile("tail-positions");
    assert_eq!(calls(&program, "direct"), expect(&[("helper", true)]));
    assert_eq!(calls(&program, "branches"), expect(&[("helper", true), ("helper", true)]));
    assert_eq!(calls(&program, "matched"), expect(&[("helper", true), ("helper", true)]));
    assert_eq!(calls(&program, "blocks"), expect(&[("helper", false), ("helper", true)]));
    assert_eq!(calls(&program, "statements"), expect(&[("helper", false), ("helper", true)]));
}

#[test]
fn the_operand_of_return_is_a_tail_position_also_inside_a_loop() {
    let program = compile("return-operand");
    assert_eq!(calls(&program, "returns"), expect(&[("helper", true), ("helper", true)]));
}

#[test]
fn a_pipe_and_a_lambda_body_are_tail_positions() {
    let program = compile("pipe-and-lambda");
    assert_eq!(calls(&program, "piped"), expect(&[("helper", true)]));
    assert_eq!(calls(&program, "lambdas"), expect(&[("helper", true)]));
}

#[test]
fn the_initializer_of_a_top_level_let_is_a_tail_position() {
    let program = compile("initializer");
    assert_eq!(calls(&program, "top"), expect(&[("helper", true)]));
}

#[test]
fn calls_in_loops_operands_arguments_conditions_and_try_are_not_tail_positions() {
    let program = compile("non-tail");
    assert_eq!(calls(&program, "loops"), expect(&[("helper", false)]));
    assert_eq!(calls(&program, "condition"), expect(&[("helper", false)]));
    assert_eq!(calls(&program, "operand"), expect(&[("helper", false)]));
    assert_eq!(calls(&program, "argument"), expect(&[("helper", true), ("helper", false)]));
    assert_eq!(calls(&program, "tries"), expect(&[("opt", false)]));
}

/// A program whose functions are reached in each of the ways there are, and one (`unused`, with what only it calls) that
/// nothing reaches. It imports a large built-in package and uses one function of it.
const REACHED_SRC: &str = r#"import "std/array"
import "kachel/network"

fn from_init(): int
  1
end

fn from_default(): int
  2
end

fn from_handler()
  print("clicked")
end

fn from_lambda(n: int): int
  n
end

fn as_value(n: int): int
  n
end

fn glow(input, p: {s: float})
  tint(p.s)
end

fn tint(s: float): Vec4
  vec4(s, s, s, 1.0)
end

let top = from_init()

component Label({n = from_default()})
  Text { text = "{n}", on_click = fn() from_handler() end }
end

fn unused(): int
  only_from_unused()
end

fn only_from_unused(): int
  3
end

pub fn main()
  let f = fn(n) from_lambda(n) end
  print([1, 2] |> array.map(as_value) |> array.map(f))
  print(network.available())
  print(top)
  Panel { id = "p", Label {}, Box { width = 10px, height = 10px, paint = [Shader(glow, {s = 1.0})] } }
end

test "the sum"
  assert(unused() == 3)
end
"#;

/// The instances of a run of `program`, by name, each with its body.
fn instances(program: &Program) -> Vec<(String, String)> {
    let entries: Vec<FnId> = program.main.into_iter().chain(program.components.iter().map(|c| c.function)).collect();
    let mono = crate::monomorphize_all_lets(program, &entries);
    mono.instances.iter().map(|i| (i.name.clone(), crate::body_lines(&i.func.body).join("\n"))).collect()
}

#[test]
fn the_program_of_a_run_has_what_the_run_reaches_and_nothing_else() {
    let analysis = analysed("reached", REACHED_SRC);
    let (all, run) = (lower(&analysis), lower_for_run(&analysis));
    let has = |program: &Program, name: &str| program.functions.iter().any(|f| f.name == name);
    for name in ["from_init", "from_default", "from_handler", "from_lambda", "as_value", "glow", "tint", "main"] {
        assert!(has(&run, name), "{name} is reached");
    }
    for name in ["unused", "only_from_unused"] {
        assert!(has(&all, name), "{name} is in the whole program");
        assert!(!has(&run, name), "{name} is not in the program of a run");
    }
    assert_eq!((all.tests.len() > 1, run.tests.len()), (true, 0), "a run has no tests");
    // The items keep their numbers, and what runs is the same.
    assert_eq!(all.main, run.main);
    assert_eq!(all.inits, run.inits);
    assert_eq!(instances(&all), instances(&run));
}

#[test]
fn a_built_in_package_costs_the_part_that_the_program_uses() {
    let analysis = analysed("part", REACHED_SRC);
    let lowered = |program: &Program| {
        program
            .functions
            .iter()
            .filter(|f| f.name.starts_with("kachel/network.") || f.name.starts_with("network."))
            .count()
    };
    let (all, run) = (lowered(&lower(&analysis)), lowered(&lower_for_run(&analysis)));
    assert!(all > 100, "the whole package: {all}");
    assert!(run * 4 < all, "{run} of {all} functions of the package");
}

#[test]
fn a_package_that_is_not_imported_is_not_analysed() {
    let analysis = analysed("alone", "pub fn main()\n  print(1)\nend\n");
    let names: Vec<&str> = analysis.packages.iter().map(|p| p.name.as_str()).collect();
    assert!(!names.iter().any(|n| n.contains("network") || n.contains("bluetooth")), "{names:?}");
}
