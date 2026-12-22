//! Unit tests of the tail-position marking of the lowering (SPEC 7): every call of a Kachel function records whether it is
//! in tail position. The calls are listed in source order (a call before the calls it contains), with their flags.

use crate::mono::children;
use crate::{lower, Expr, ExprKind, Program};
use kachel_sema::{analyze, Arg};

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
    lower(&analysis)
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

const MOTION_SRC: &str = r#"import "kachel/motion"
import "kachel/style" as s

component Bar()
  Box { width = motion.spring(10px, motion.smooth), style = [s.w_px(1px), s.bg(motion.tween(#ff0000, {duration = 200ms, easing = s.ease_out}))] }
end
"#;

/// The labels of the props of every element in `e`, in source order.
fn element_prop_labels(e: &Expr, out: &mut Vec<String>) {
    if let ExprKind::Element { props, .. } = &e.kind {
        out.extend(props.iter().map(|(label, _)| label.to_string()));
    }
    for child in children(e) {
        element_prop_labels(child, out);
    }
}

#[test]
fn an_animated_prop_and_an_animated_utility_lower_to_animation_props() {
    let program = compile_src("motion-props", MOTION_SRC);
    let function = program.functions.iter().find(|f| f.name == "Bar").expect("the component Bar");
    let mut labels = Vec::new();
    element_prop_labels(&function.body, &mut labels);
    assert!(labels.contains(&"$spring:width".to_string()), "labels: {labels:?}");
    assert!(labels.contains(&"$tween:style:1".to_string()), "labels: {labels:?}");
    assert!(!labels.iter().any(|l| l == "$spring:style:0" || l == "$tween:style:0"), "labels: {labels:?}");
}
