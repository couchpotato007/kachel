//! Unit tests of the WGSL of a Kachel shader function (ADR 0083, M8-07): the generated text, the subset and the check.

use super::*;
use kachel_sema::{analyze, Arg};

/// Checks and lowers a program written to a file of its own (the tests run in parallel).
fn program(tag: &str, src: &str) -> Program {
    let dir = std::env::temp_dir().join({
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        format!("kachel-wgsl-{}-{n}", std::process::id())
    });
    std::fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join(format!("{tag}.kl"));
    std::fs::write(&file, src).expect("the program is written");
    let analysis = analyze(&[Arg { display: format!("{tag}.kl"), path: file }]).expect("the program is read");
    assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
    crate::lower(&analysis)
}

/// A shader that reads `pos` and `size` only, with a `Length`-free parameter record.
const GLOSS: &str = "fn gloss(input, p: {strength: float, tint: Vec4})
  let k = input.pos.x / input.size.x
  p.tint * (p.strength * k)
end

component Gloss()
  Box { paint = [Shader(gloss, {strength = 0.5, tint = #38bdf8ff})] }
end
";

fn only(program: &Program) -> ShaderFunction {
    assert_eq!(program.shader_functions.len(), 1, "one shader function");
    program.shader_functions[0].clone()
}

#[test]
fn a_shader_function_is_generated_and_naga_accepts_it() {
    let p = program("gloss", GLOSS);
    let shader = only(&p);
    let text = generate(&p, &shader).expect("the subset holds");
    assert!(text.contains("fn kl_0_gloss(v0: KlRec1, v1: KlRec2) -> vec4f"), "{text}");
    assert!(text.contains("fn paint(in: Input, p: Params) -> vec4f"), "{text}");
    check(&text, &shader, &p).expect("naga accepts the text");
}

#[test]
fn time_and_pointer_are_passed_only_when_a_function_reads_them() {
    let p = program("gloss_reads", GLOSS);
    let text = generate(&p, &only(&p)).expect("the subset holds");
    assert!(!text.contains("in.time") && !text.contains("in.pointer"), "{text}");
    assert!(text.contains("in.pos") && text.contains("in.size"), "{text}");
}

#[test]
fn a_literal_division_by_zero_is_bound_so_that_naga_accepts_it() {
    let src = "fn gloss(input, p: {strength: float, tint: Vec4})
  let z = 1.0 / 0.0
  p.tint * (p.strength * z)
end

component Gloss()
  Box { paint = [Shader(gloss, {strength = 0.5, tint = #38bdf8ff})] }
end
";
    let p = program("zero", src);
    let shader = only(&p);
    let text = generate(&p, &shader).expect("the subset holds");
    check(&text, &shader, &p).expect("naga accepts the bound literal");
}

#[test]
fn a_known_input_field_is_a_vector_in_the_body() {
    let src = "fn gloss(input, p: {strength: float, tint: Vec4})
  vec4(input.pos * p.strength, 0.0, 1.0)
end

component Gloss()
  Box { paint = [Shader(gloss, {strength = 0.5, tint = #38bdf8ff})] }
end
";
    let p = program("known", src);
    let shader = only(&p);
    let text = generate(&p, &shader).expect("the subset holds");
    check(&text, &shader, &p).expect("naga accepts the text");
}

#[test]
fn text_that_naga_refuses_is_e0026_for_the_compiler() {
    let p = program("gloss_refused", GLOSS);
    let shader = only(&p);
    let refused = check("fn paint(in: Input, p: Params) -> vec4f { return vec4f(1.0, ; }", &shader, &p)
        .expect_err("naga refuses the text");
    assert_eq!(refused.code, "E0026");
    assert!(
        refused.message.starts_with("internal error: the WGSL made from `gloss` is refused: "),
        "{}",
        refused.message
    );
}

#[test]
fn a_string_is_refused_at_the_expression_with_e0346() {
    let src = "fn gloss(input, p: {strength: float, tint: Vec4})
  let s = \"x\"
  p.tint
end

component Gloss()
  Box { paint = [Shader(gloss, {strength = 0.5, tint = #38bdf8ff})] }
end
";
    let p = program("string", src);
    let refusals = generate(&p, &only(&p)).expect_err("a string cannot run on the GPU");
    assert_eq!(refusals.len(), 1, "{refusals:?}");
    assert_eq!(refusals[0].code, "E0346");
    assert_eq!(refusals[0].message, "a string cannot run on the GPU");
}

/// A shader whose input is closed to the fields it reads (A2): `pos` and `size` only.
const CLOSED: &str = "fn closed(input: {pos: Vec2, size: Vec2}, p: {strength: float, tint: Vec4})
  p.tint * (p.strength * input.pos.x / input.size.x)
end

component Closed()
  Box { paint = [Shader(closed, {strength = 0.5, tint = #38bdf8ff})] }
end
";

#[test]
fn the_entry_passes_the_fields_of_the_input_the_function_reads() {
    // The entry builds the input record from the fields of the root's input type, read from `in`.
    let p = program("closed", CLOSED);
    let shader = only(&p);
    let text = generate(&p, &shader).expect("the subset holds");
    assert!(text.contains("KlRec1(in.pos, in.size)"), "{text}");
    assert!(!text.contains("in.time") && !text.contains("in.pointer"), "{text}");
    check(&text, &shader, &p).expect("naga accepts the text");
}

#[test]
fn the_input_type_of_a_shader_is_the_one_of_the_checker_with_known_fields() {
    // A field read gets its known type (`pos` is a `Vec2`, so `.x` works on it without an annotation).
    let p = program("gloss_known", GLOSS);
    let shader = only(&p);
    let text = generate(&p, &shader).expect("the subset holds");
    assert!(text.contains("f_pos: vec2f") && text.contains("f_size: vec2f"), "{text}");
    assert!(!text.contains("f_time") && !text.contains("f_pointer"), "{text}");
}

#[test]
fn calls_that_pass_the_same_parameters_in_another_order_share_one_shader() {
    // The parameters are the types the function takes, in its record's order; a `Length` for a `float` is
    // the same parameter as a `float`.
    let src = "fn gloss(input, p: {a: float, b: float})
  vec4(p.a, p.b, 0.0, 1.0)
end

component Shared()
  Box { paint = [Shader(gloss, {a = 0.5, b = 1.0})] }
  Box { paint = [Shader(gloss, {b = 3px, a = 1.0})] }
end
";
    let p = program("shared", src);
    assert_eq!(p.shader_functions.len(), 1, "{:?}", p.shader_functions);
    assert_eq!(p.shader_functions[0].name, "fn gloss");
    assert_eq!(p.shader_functions[0].params, vec![("a".to_string(), Ty::Float), ("b".to_string(), Ty::Float)]);
}

#[test]
fn a_generic_function_has_one_shader_per_call_type_with_numbered_names() {
    // `flat` leaves the type of `c` open, so each call type is an instance of its own; the names are
    // `fn flat`, `fn flat #2`, `fn flat #3` in the order of the parameter types (`Vec4` sorts last).
    let src = "fn flat(input, p)
  let unused = p.c
  vec4(1.0, 0.0, 0.0, 1.0)
end

component Generic()
  Box { paint = [Shader(flat, {c = #ff0000ff})] }
  Box { paint = [Shader(flat, {c = 0.5})] }
  Box { paint = [Shader(flat, {c = 3})] }
end
";
    let p = program("generic", src);
    let names: Vec<&str> = p.shader_functions.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, vec!["fn flat", "fn flat #2", "fn flat #3"], "{:?}", p.shader_functions);
    let types: Vec<&Ty> = p.shader_functions.iter().map(|s| &s.params[0].1).collect();
    assert_eq!(types, vec![&Ty::Float, &Ty::Int, &Ty::Vec(4)]);
    for shader in &p.shader_functions {
        let text = generate(&p, shader).expect("the subset holds");
        check(&text, shader, &p).expect("naga accepts the text");
    }
}

#[test]
fn parameters_named_like_wgsl_words_are_members_with_their_kachel_names() {
    // The members of `Params` are `f_LABEL`, so `filter`, `target` and `loop` are no WGSL words; the
    // compiled parameters keep the Kachel names (the packing finds them by name).
    let src = "fn words(input, p: {filter: float, target: float, loop: Vec4})
  p.loop * (p.filter + p.target)
end

component Words()
  Box { paint = [Shader(words, {filter = 0.5, target = 1.0, loop = #38bdf8ff})] }
end
";
    let p = program("words", src);
    let shader = only(&p);
    let text = generate(&p, &shader).expect("the subset holds");
    let compiled = check(&text, &shader, &p).expect("naga accepts the text");
    let names: Vec<&str> = compiled.params.iter().map(|q| q.name.as_str()).collect();
    assert_eq!(names, vec!["filter", "loop", "target"], "{text}");
}

#[test]
fn a_let_is_a_let_and_only_an_assigned_slot_is_a_var() {
    // `let a` stays a `let`; `var k` is a `var` because `k` is assigned.
    let src = "fn tone(input, p: {tint: Vec4})
  let a = p.tint
  var k = 0.5
  k = k * 2.0
  a * k
end

component Tone()
  Box { paint = [Shader(tone, {tint = #38bdf8ff})] }
end
";
    let p = program("tone", src);
    let shader = only(&p);
    let text = generate(&p, &shader).expect("the subset holds");
    assert!(text.contains("    let v") && text.contains(": vec4f = "), "{text}");
    assert!(text.contains("    var v") && text.contains(": f32 = "), "{text}");
    assert!(!text.contains("var v0: vec4f"), "{text}");
    check(&text, &shader, &p).expect("naga accepts the text");
}

/// Every function of `std/math`, in number and vector form, the constants, and the built-ins that a
/// shader may call: one shader that uses them all.
const EVERY_MATH: &str = "import \"std/math\"

fn every(input, p: {s: float, i: int, j: int, v: Vec2, w: Vec3, c: Vec4})
  let f1 = math.clamp(p.s, 0.0, 1.0) + math.mix(p.s, 2.0, 0.5) + math.step(0.5, p.s)
  let f2 = math.smoothstep(0.0, 1.0, p.s) + math.fract(p.s) + math.sqrt(p.s) + math.pow(p.s, 2.0)
  let f3 = math.floor(p.s) + math.ceil(p.s) + math.round(p.s) + math.trunc(p.s) + math.fabs(p.s)
  let f4 = math.sin(p.s) + math.cos(p.s) + math.tan(p.s) + math.exp(p.s) + math.ln(p.s) + math.log10(p.s)
  let f5 = math.atan2(p.s, 1.0) + math.pi + math.e + math.inf + math.nan + float(p.i) + float(int(p.s))
  let f6 = math.length(p.v) + math.distance(p.v, p.v) + math.dot(p.v, p.v) + math.length(p.w) + math.dot(p.w, p.w)
  let f7 = math.length(p.c) + math.distance(p.c, p.c) + math.dot(p.c, p.c) + math.distance(p.w, p.w)
  let f8 = min(p.s, 1.0) + max(p.s, 1.0)
  let i8 = min(p.i, p.j) + max(p.i, p.j) + math.abs(p.i)
  let g1 = math.wrapping_add(p.i, p.j) + math.wrapping_sub(p.i, p.j) + math.wrapping_mul(p.i, p.j)
  let b1 = (if math.is_nan(p.s) then 1.0 else 0.0 end) + (if math.is_finite(p.s) then 1.0 else 0.0 end)
  let nz = math.noise(p.v) + math.noise(vec2(p.s, p.s))
  let total = f1 + f2 + f3 + f4 + f5 + f6 + f7 + f8 + b1 + float(i8) + float(g1) + nz
  let v2 = math.clamp(p.v, p.v, p.v) + math.mix(p.v, p.v, 0.5) + math.step(p.v, p.v) + math.smoothstep(p.v, p.v, p.v)
  let v3 = math.fract(p.v) + math.normalize(p.v) + math.abs(p.v) + math.fabs(p.v) + math.floor(p.v) + math.ceil(p.v)
  let v4 = math.round(p.v) + math.trunc(p.v) + math.sqrt(p.v) + math.sin(p.v) + math.cos(p.v) + math.exp(p.v)
  let w2 = math.clamp(p.w, p.w, p.w) + math.mix(p.w, p.w, 0.5) + math.step(p.w, p.w) + math.smoothstep(p.w, p.w, p.w)
  let w3 = math.fract(p.w) + math.normalize(p.w) + math.abs(p.w) + math.fabs(p.w) + math.floor(p.w) + math.ceil(p.w)
  let w4 = math.round(p.w) + math.trunc(p.w) + math.sqrt(p.w) + math.sin(p.w) + math.cos(p.w) + math.exp(p.w)
  let c2 = math.clamp(p.c, p.c, p.c) + math.mix(p.c, p.c, 0.5) + math.step(p.c, p.c) + math.smoothstep(p.c, p.c, p.c)
  let c3 = math.fract(p.c) + math.normalize(p.c) + math.abs(p.c) + math.fabs(p.c) + math.floor(p.c) + math.ceil(p.c)
  let c4 = math.round(p.c) + math.trunc(p.c) + math.sqrt(p.c) + math.sin(p.c) + math.cos(p.c) + math.exp(p.c)
  let vec = vec2(v2.x + v3.x + v4.x, w2.x + w3.x) + vec2(w4.x, c2.x)
  vec4(vec.x + c3.x + c4.x, vec.y + v2.y, w2.z + w3.z + w4.z, c2.w + c3.w + c4.w) * total
end

component Every()
  Box { paint = [Shader(every, {s = 0.5, i = 3, j = 2, v = vec2(0.5, 0.25), w = vec3(0.5, 0.25, 1.0), c = #00000000})] }
end
";

#[test]
fn every_std_math_function_compiles_in_number_and_vector_form() {
    // Each function of `std/math` in number and vector form, and the built-ins, go through
    // naga. The shader is only checked here; `render/kachel_shader_forms` compares values with the CPU.
    // `kachel doc` says of each of them that it runs on the GPU, so none may be missing in this program.
    let natives = kachel_std::intrinsics_of("std/math").map(|i| i.name);
    let source = include_str!("../../kachel-std/std/math/math.kl");
    let written = source.lines().filter_map(|l| l.strip_prefix("pub fn ")?.split('(').next());
    for name in natives.chain(written) {
        assert!(EVERY_MATH.contains(&format!("math.{name}(")), "`math.{name}` is not in the program");
    }
    let p = program("every", EVERY_MATH);
    let shader = only(&p);
    let text = match generate(&p, &shader) {
        Ok(text) => text,
        Err(refusals) => panic!("refused: {refusals:?}"),
    };
    check(&text, &shader, &p).expect("naga accepts the text");
}

#[test]
fn literal_arguments_of_built_in_functions_are_not_folded() {
    // Naga folds a built-in of literal arguments and refuses some of them (`sqrt(-1.0)`, `ln(0.0)`): the
    // literal arguments are bound to a `var` first.
    let src = "import \"std/math\"

fn folded(input, p: {s: float, t: Vec4})
  let a = math.sqrt(-1.0) + math.ln(0.0) + math.pow(0.0, -1.0)
  let b = math.atan2(0.0, 0.0) + math.log10(0.0) + math.exp(1000.0) + math.sin(1.0e30)
  p.t * (p.s * a * b)
end

component Folded()
  Box { paint = [Shader(folded, {s = 0.5, t = #38bdf8ff})] }
end
";
    let p = program("folded", src);
    let shader = only(&p);
    let text = generate(&p, &shader).expect("the subset holds");
    check(&text, &shader, &p).expect("naga accepts the text");
}

#[test]
fn a_return_in_a_branch_is_followed_by_more_code() {
    // A `return` inside an `if` leaves the function there; the code after the `if` runs otherwise.
    let src = "fn early(input, p: {s: float, t: Vec4})
  if p.s < 0.0 then
    return p.t
  end
  p.t * p.s
end

component Early()
  Box { paint = [Shader(early, {s = 0.5, t = #38bdf8ff})] }
end
";
    let p = program("early", src);
    let shader = only(&p);
    let text = generate(&p, &shader).expect("the subset holds");
    assert!(text.contains("return"), "{text}");
    check(&text, &shader, &p).expect("naga accepts the text");
}

/// Analyses a program written to a file of its own, as `attach_shader_functions` takes it.
fn analysed(tag: &str, src: &str) -> kachel_sema::Analysis {
    let dir = std::env::temp_dir().join({
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        format!("kachel-wgsl-analysed-{}-{n}", std::process::id())
    });
    std::fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join(format!("{tag}.kl"));
    std::fs::write(&file, src).expect("the program is written");
    let analysis = analyze(&[Arg { display: format!("{tag}.kl"), path: file }]).expect("the program is read");
    assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
    analysis
}

#[test]
fn a_refused_place_reached_by_two_shaders_is_reported_once_with_its_call() {
    // `tag` holds a string, and two shaders reach it: one refusal, labelled at the first `Shader` call (of
    // `one`, the first by name), with the function named as written.
    let src = "fn tag(v: Vec4)
  let s = \"a\"
  v
end

fn one(input, p: {s: float, t: Vec4})
  tag(p.t) * p.s
end

fn two(input, p: {s: float, t: Vec4})
  tag(p.t) * (p.s + 1.0)
end

component Both()
  Box { paint = [Shader(one, {s = 0.5, t = #38bdf8ff})] }
  Box { paint = [Shader(two, {s = 0.5, t = #38bdf8ff})] }
end
";
    let mut analysis = analysed("tag", src);
    let refusals = attach_shader_functions(&mut analysis);
    assert_eq!(refusals.len(), 1, "{refusals:?}");
    assert_eq!(refusals[0].code, "E0346");
    assert_eq!(refusals[0].message, "a string cannot run on the GPU");
    let site = refusals[0].site.as_ref().expect("the refusal names its call");
    assert_eq!(site.function, "one");
    assert_eq!(site.file, "tag.kl");
}

#[test]
fn a_var_operand_keeps_its_value_when_a_later_operand_assigns_it() {
    let src = "fn gloss(input)
  var x = input.pos.x
  let y = x + (if input.pos.y > 1.0 then
    x = 5.0
    x
  else 0.0 end)
  vec4(y, x, 0.0, 1.0)
end

component Gloss()
  Box { paint = [Shader(gloss)] }
end
";
    let p = program("operand_order", src);
    let shader = only(&p);
    let text = generate(&p, &shader).expect("the subset holds");
    check(&text, &shader, &p).expect("naga accepts the text");
    let read = text.find("= v1;").expect("the first operand is read into a name");
    let assigned = text.find("v1 = 5.0f;").expect("the branch assigns");
    assert!(read < assigned, "{text}");
}

#[test]
fn a_top_level_let_with_calls_and_locals_is_a_function_of_its_own() {
    let src = "import \"std/math\"

fn twice(x)
  x * 2.0
end

let edge = math.sqrt(twice(math.pi))

fn gloss(input)
  let a = input.pos.x
  vec4(a * edge, edge, math.pi, 1.0)
end

component Gloss()
  Box { paint = [Shader(gloss)] }
end
";
    let p = program("top_level_let", src);
    let shader = only(&p);
    let text = generate(&p, &shader).expect("the subset holds");
    check(&text, &shader, &p).expect("naga accepts the text");
}

#[test]
fn a_while_loop_with_break_continue_and_an_early_return_is_generated() {
    // `while` is a `loop` whose condition runs at each turn; `break` and `continue` leave or repeat it, and a
    // `return` inside it leaves the function (ADR 0083, point 3).
    let src = "fn loops(input, p: {s: float, t: Vec4})
  var k = 0.0
  while k < 10.0 do
    k = k + 1.0
    if k > p.s * 10.0 then break end
    if k < 2.0 then continue end
    if k > 8.5 then return p.t end
  end
  p.t * k
end

component Loops()
  Box { paint = [Shader(loops, {s = 0.5, t = #38bdf8ff})] }
end
";
    let p = program("while_loop", src);
    let shader = only(&p);
    let text = generate(&p, &shader).expect("the subset holds");
    assert!(text.contains("loop {") && text.contains("break;") && text.contains("continue;"), "{text}");
    check(&text, &shader, &p).expect("naga accepts the text");
}

#[test]
fn a_function_whose_body_always_returns_from_a_loop_gets_a_return_value() {
    // The loop never ends by its condition, so the tail is unreachable: naga must still see a `return` of a value.
    let src = "fn spin(input, p: {s: float, t: Vec4})
  var k = 0.0
  while true do
    k = k + p.s
    if k > 1.0 then return p.t end
  end
  return p.t
end

component Spin()
  Box { paint = [Shader(spin, {s = 0.5, t = #38bdf8ff})] }
end
";
    let p = program("spin", src);
    let shader = only(&p);
    let text = generate(&p, &shader).expect("the subset holds");
    check(&text, &shader, &p).expect("naga accepts the text");
}

#[test]
fn a_for_loop_over_a_range_steps_in_its_continuing_block_so_that_continue_steps_too() {
    // `for i in range(a, b)`: the bounds are evaluated once, in order; the counter is a hidden `var` that the
    // `continuing` block steps, so a `continue` in the body reaches the next value (ADR 0083, point 2).
    let src = "fn sums(input, p: {s: float, t: Vec4})
  var total = 0.0
  for i in range(0, 4) do
    if i == 2 then continue end
    total = total + float(i)
  end
  p.t * total
end

component Sums()
  Box { paint = [Shader(sums, {s = 0.5, t = #38bdf8ff})] }
end
";
    let p = program("for_range", src);
    let shader = only(&p);
    let text = generate(&p, &shader).expect("the subset holds");
    assert!(text.contains("continuing {") && text.contains("continue;"), "{text}");
    check(&text, &shader, &p).expect("naga accepts the text");
}

#[test]
fn a_range_that_is_no_loop_head_is_refused() {
    let src = "fn gloss(input, p: {s: float, t: Vec4})
  let r = range(0, 4)
  p.t * p.s
end

component Gloss()
  Box { paint = [Shader(gloss, {s = 0.5, t = #38bdf8ff})] }
end
";
    let p = program("range_value", src);
    let refusals = generate(&p, &only(&p)).expect_err("a range as a value cannot run on the GPU");
    assert_eq!(refusals[0].message, "a range as a value cannot run on the GPU");
    assert_eq!(refusals[0].code, "E0346");
}

#[test]
fn a_part_of_a_var_is_assigned_as_a_member() {
    // `c.x = 0.5` assigns the member of the `var` (ADR 0083, point 1); the record's fields are `f_LABEL`.
    let src = "fn part(input, p: {s: float, t: Vec4})
  var c = p.t
  c.x = p.s
  var r = {a = 1.0, b = 2.0}
  r.a = r.b * 2.0
  vec4(c.x + r.a, c.y, c.z, c.w)
end

component Part()
  Box { paint = [Shader(part, {s = 0.5, t = #38bdf8ff})] }
end
";
    let p = program("part", src);
    let shader = only(&p);
    let text = generate(&p, &shader).expect("the subset holds");
    assert!(text.contains(".x = ") && text.contains(".f_a = "), "{text}");
    check(&text, &shader, &p).expect("naga accepts the text");
}

#[test]
fn a_match_with_guards_tuples_records_and_payload_free_enums_is_generated() {
    // `match` is a chain of tests with a flag (no `switch`); a guard is tried after its pattern binds. Tuples and
    // records are structs, an enum without payload is its tag, and `==` compares the components (ADR 0083, point 4).
    let src = "enum Mode
  Dim
  Lit
end

fn pick(input, p: {s: float, t: Vec4})
  let pair = (p.s, 2)
  let rec = {a = p.t, b = 1.0}
  let mode = if p.s > 0.1 then Dim else Lit end
  let v = match pair
    (x, 2) if x > 0.2 => x
    (x, _) => 0.0
  end
  let same = if rec == {a = p.t, b = 1.0} then 1.0 else 0.0 end
  let m = match mode
    Dim => 1.0
    Lit => 2.0
  end
  p.t * (v + same + m)
end

component Pick()
  Box { paint = [Shader(pick, {s = 0.5, t = #38bdf8ff})] }
end
";
    let p = program("match_tuple", src);
    let shader = only(&p);
    let text = generate(&p, &shader).expect("the subset holds");
    assert!(text.contains("struct KlRec") && text.contains(".f0"), "{text}");
    check(&text, &shader, &p).expect("naga accepts the text");
}

#[test]
fn a_recursion_through_other_functions_names_the_cycle() {
    // `ping` calls `pong`, which calls `ping`: the refusal names the cycle, from the first function of it.
    let src = "fn ping(x)
  pong(x - 1.0)
end

fn pong(x)
  if x > 0.0 then ping(x) else x end
end

fn gloss(input, p: {s: float, t: Vec4})
  p.t * ping(p.s)
end

component Gloss()
  Box { paint = [Shader(gloss, {s = 0.5, t = #38bdf8ff})] }
end
";
    let p = program("cycle", src);
    let refusals = generate(&p, &only(&p)).expect_err("a recursion cannot run on the GPU");
    assert_eq!(refusals.len(), 1, "{refusals:?}");
    assert_eq!(refusals[0].code, "E0346");
    assert_eq!(refusals[0].message, "the recursion `ping -> pong -> ping` cannot run on the GPU");
}

#[test]
fn a_program_with_errors_is_not_lowered_for_its_shaders() {
    // `check` runs the shader step even when the program has errors; lowering a program that did not check would
    // reach a name that sema refused. The step therefore does nothing for such a program.
    let src = "fn gloss(input, p: {s: float, t: Vec4})
  p.t * looks.hidden(p.s)
end

component Gloss()
  Box { paint = [Shader(gloss, {s = 0.5, t = #38bdf8ff})] }
end
";
    let dir = std::env::temp_dir().join(format!("kachel-wgsl-errors-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("errors.kl");
    std::fs::write(&file, src).expect("the program is written");
    let mut analysis = analyze(&[Arg { display: "errors.kl".into(), path: file }]).expect("the program is read");
    assert!(!analysis.diagnostics.is_empty(), "the program has an undefined name");
    let refusals = attach_shader_functions(&mut analysis);
    assert!(refusals.is_empty(), "{refusals:?}");
}

#[test]
fn a_loop_that_cannot_end_is_refused_and_one_with_a_way_out_is_not() {
    let shader = |body: &str| {
        let src = format!(
            "fn gloss(input)\n  var x = input.pos.x\n  while true do\n{body}\n  end\n  vec4(x, 0.0, 0.0, 1.0)\nend\n
component Gloss()\n  Box {{ paint = [Shader(gloss)] }}\nend\n"
        );
        let p = program("endless", &src);
        let shader = only(&p);
        let text = generate(&p, &shader)?;
        check(&text, &shader, &p).map_err(|r| vec![r])
    };
    for endless in ["    x = x + 1.0", "    for i in range(0, 3) do\n      break\n    end"] {
        let refused = shader(endless).expect_err("the loop has no way out");
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert_eq!(refused[0].message, "a loop without an end cannot run on the GPU");
        assert_eq!(refused[0].span.start.line, 3);
    }
    for ending in [
        "    x = x + 1.0\n    if x > 9.0 then break end",
        "    for i in range(0, 3) do\n      if i == 2 then return vec4(x, 0.0, 0.0, 1.0) end\n    end",
    ] {
        shader(ending).expect("the loop has a way out");
    }
}

#[test]
fn a_recursion_whose_types_grow_is_refused() {
    let src = "fn deep(x: a, n: int): float
  if n == 0 then 1.0 else deep((x, x), n - 1) end
end

fn gloss(input)
  vec4(deep(input.pos.x, 3), 0.0, 0.0, 1.0)
end

component Gloss()
  Box { paint = [Shader(gloss)] }
end
";
    let p = program("growing", src);
    let refused = generate(&p, &only(&p)).expect_err("it is not compiled");
    assert_eq!(refused[0].message, "a recursion whose types grow cannot run on the GPU");
}

/// A paint whose shader function hands the whole input to a helper (ADR 0083, #193). The helper's body decides what it
/// reads.
fn with_helper(helper: &str, body: &str) -> String {
    format!(
        "{helper}

fn gloss(input, p: {{strength: float, tint: Vec4}})
  {body}
end

component Gloss()
  Box {{ paint = [Shader(gloss, {{strength = 0.5, tint = #38bdf8ff}})] }}
end
"
    )
}

#[test]
fn a_helper_given_the_whole_input_that_reads_only_pos_does_not_read_time() {
    let src = with_helper(
        "fn spot(i: ShaderInput)
  i.pos
end",
        "let q = spot(input)
  p.tint * (p.strength * q.x)",
    );
    let p = program("helper_pos", &src);
    let text = generate(&p, &only(&p)).expect("the subset holds");
    assert!(text.contains("in.pos"), "{text}");
    assert!(!text.contains("in.time") && !text.contains("in.pointer"), "{text}");
    check(&text, &only(&p), &p).expect("naga accepts the text");
}

#[test]
fn a_helper_given_the_whole_input_that_reads_time_counts_it() {
    let src = with_helper(
        "fn wave(i: ShaderInput)
  vec2(i.time, 0.0)
end",
        "p.tint * (p.strength * wave(input).x)",
    );
    let p = program("helper_time", &src);
    let text = generate(&p, &only(&p)).expect("the subset holds");
    assert!(text.contains("in.time"), "{text}");
    assert!(!text.contains("in.pointer"), "{text}");
}

#[test]
fn a_helper_given_the_time_as_a_float_counts_it_at_the_caller() {
    let src = with_helper(
        "fn fade(t)
  t * 2.0
end",
        "p.tint * (p.strength * fade(input.time))",
    );
    let p = program("helper_float", &src);
    let text = generate(&p, &only(&p)).expect("the subset holds");
    assert!(text.contains("in.time"), "{text}");
    assert!(!text.contains("in.pointer"), "{text}");
}

#[test]
fn a_helper_that_reads_the_pointer_counts_it() {
    let src = with_helper(
        "fn near(i: ShaderInput)
  i.pointer
end",
        "p.tint * (p.strength * near(input).x)",
    );
    let p = program("helper_pointer", &src);
    let text = generate(&p, &only(&p)).expect("the subset holds");
    assert!(text.contains("in.pointer"), "{text}");
    assert!(!text.contains("in.time"), "{text}");
}

#[test]
fn a_destructuring_let_of_the_input_that_names_time_counts_it() {
    let src = with_helper("", "let {time} = input\n  p.tint * (p.strength * time)");
    let p = program("let_time", &src);
    let text = generate(&p, &only(&p)).expect("the subset holds");
    assert!(text.contains("in.time"), "{text}");
    assert!(!text.contains("in.pointer"), "{text}");
}

#[test]
fn a_match_that_destructures_the_input_and_names_pointer_counts_it() {
    let src = with_helper(
        "",
        "match input
    {pointer} => p.tint * (p.strength * pointer.x)
  end",
    );
    let p = program("match_pointer", &src);
    let text = generate(&p, &only(&p)).expect("the subset holds");
    assert!(text.contains("in.pointer"), "{text}");
    assert!(!text.contains("in.time"), "{text}");
}

#[test]
fn a_comparison_of_the_whole_input_reads_all_its_fields() {
    let src = "fn gloss(input: ShaderInput)
  var copy = input
  copy.pos = vec2(1.0, 2.0)
  vec4(if copy == input then 1.0 else 0.0 end, 0.0, 0.0, 1.0)
end

component Gloss()
  Box { paint = [Shader(gloss)] }
end
";
    let p = program("input_equal", src);
    let text = generate(&p, &only(&p)).expect("the subset holds");
    for field in ["in.pos", "in.size", "in.time", "in.pointer", "in.scale"] {
        assert!(text.contains(field), "{field}: {text}");
    }
}

#[test]
fn a_parameter_written_as_color_or_length_takes_a_value_of_that_type() {
    let src = "fn gloss(input, p: {edge: Length, tint: Color})
  if input.pos.x < float(p.edge) then vec4(p.tint) else vec4(0.0, 0.0, 0.0, 1.0) end
end

component Gloss()
  Box { paint = [Shader(gloss, {edge = 3px ~ Linear(100ms), tint = #ff000080 ~ Linear(100ms)})] }
end
";
    let p = program("written_types", src);
    let shader = only(&p);
    let text = generate(&p, &shader).expect("the subset holds");
    check(&text, &shader, &p).expect("naga accepts the text");
}

/// A Kachel function as an effect (ADR 0083, #194): its input reads `content` as a call, with a margin.
const FADE: &str = "fn fade(input, p: {amount: float})
  input.content(input.pos) * p.amount
end

component Fx()
  Box { effect = Shader(fade, {amount = 0.5}, {margin = 12px}) }
end
";

#[test]
fn an_effect_function_checks_and_its_input_reads_content_as_a_call() {
    let p = program("fade", FADE);
    let shader = only(&p);
    assert_eq!(shader.use_, kachel_shader::Use::Effect);
    let text = generate(&p, &shader).expect("the subset holds");
    assert!(text.contains("fn effect(in: Input, p: Params) -> vec4f"), "{text}");
    assert!(text.contains("content(v0)") || text.contains("content(t"), "{text}");
    check(&text, &shader, &p).expect("naga accepts the text");
}

/// A helper that gets `input.content` as a function value calls it on the GPU (ADR 0083, point 5): the helper's
/// parameter is not in its signature, and its call samples the picture.
const HELPER: &str = "fn sample(f, pos)
  f(pos)
end

fn fade(input, p: {amount: float})
  sample(input.content, input.pos) * p.amount
end

component Fx()
  Box { effect = Shader(fade, {amount = 0.5}, {margin = 12px}) }
end
";

#[test]
fn an_effect_hands_content_to_a_helper_as_a_function_value() {
    let p = program("fade", HELPER);
    let shader = only(&p);
    let text = generate(&p, &shader).expect("the subset holds");
    assert!(text.contains("= content(v1);"), "the helper samples the picture: {text}");
    assert!(text.contains("(v1: vec2f) -> vec4f {"), "the function value is no parameter: {text}");
    check(&text, &shader, &p).expect("naga accepts the text");
}

/// A named function handed on to a helper is no `content`: it is refused on the GPU (E0346).
const HANDED: &str = "fn apply(f, pos)
  f(pos)
end

fn spin(q)
  vec4(#ffffffff)
end

fn fade(input)
  apply(spin, input.pos)
end

component Fx()
  Box { effect = Shader(fade, {}, {margin = 12px}) }
end
";

#[test]
fn a_named_function_handed_on_to_a_helper_is_refused() {
    let p = program("fade", HANDED);
    let shader = only(&p);
    let refusals = generate(&p, &shader).expect_err("a function value other than content is refused");
    assert!(refusals.iter().all(|r| r.code == "E0346"), "{refusals:?}");
    assert!(!refusals.is_empty());
}

/// A call of a function value samples `content` only when the value is `content`: a lambda or an `if` between
/// function values is refused on the GPU (ADR 0083, #194).
const LAMBDA_CALL: &str = "fn fade(input)
  (fn(q) vec4(#ff0000ff) end)(input.pos)
end

component Fx()
  Box { effect = Shader(fade, {}, {margin = 12px}) }
end
";

#[test]
fn a_lambda_called_in_an_effect_is_refused_and_not_sampled_as_content() {
    let p = program("lambda_call", LAMBDA_CALL);
    let shader = only(&p);
    let refusals = generate(&p, &shader).expect_err("a lambda is no `content`");
    assert!(refusals.iter().all(|r| r.code == "E0346"), "{refusals:?}");
    assert!(!refusals.is_empty());
}

const IF_CALL: &str = "fn fade(input)
  (if input.pos.x > 0.0 then input.content else input.content end)(input.pos)
end

component Fx()
  Box { effect = Shader(fade, {}, {margin = 12px}) }
end
";

#[test]
fn an_if_between_function_values_is_refused_on_the_gpu() {
    let p = program("if_call", IF_CALL);
    let shader = only(&p);
    let refusals = generate(&p, &shader).expect_err("an `if` between function values is refused");
    assert!(refusals.iter().all(|r| r.code == "E0346"), "{refusals:?}");
    assert!(!refusals.is_empty());
}

/// A field of function type reads `content` only when its base is the input: a record of a named function
/// that is called through its field is refused on the GPU.
const FIELD_OF_RECORD: &str = "fn spin(q)
  vec4(#ffffffff)
end

fn fade(input)
  {f = spin}.f(input.pos)
end

component Fx()
  Box { effect = Shader(fade, {}, {margin = 12px}) }
end
";

#[test]
fn a_function_field_of_another_record_is_not_sampled_as_content() {
    let p = program("field_of_record", FIELD_OF_RECORD);
    let shader = only(&p);
    let refusals = generate(&p, &shader).expect_err("the named function in the record is refused");
    assert!(refusals.iter().all(|r| r.code == "E0346"), "{refusals:?}");
    assert!(!refusals.is_empty());
}

/// A tuple member of function type is `content` and has no member in the struct; the other members keep their index.
/// The tuple has no `.0` syntax: its items are reached by a pattern, which the lowering uses too.
const TUPLE_CONTENT: &str = "fn fade(input)
  let (at, f) = (input.pos, input.content)
  let (g, _) = (input.content, at)
  f(at) * g(at)
end

component Fx()
  Box { effect = Shader(fade, {}, {margin = 12px}) }
end
";

#[test]
fn a_tuple_member_of_function_type_is_content_and_the_others_keep_their_index() {
    let p = program("tuple_content", TUPLE_CONTENT);
    let shader = only(&p);
    let text = generate(&p, &shader).expect("the subset holds");
    assert!(text.contains("content(") && text.contains("    f1: vec2f,"), "{text}");
    assert!(text.contains("f0:"), "{text}");
    check(&text, &shader, &p).expect("naga accepts the text");
}

/// A record pattern that binds `content` names the picture: nothing is bound for it, and the call samples it
///. The read of `pos` counts as a read of the input.
const RECORD_PATTERN: &str = "fn fade(input)
  let {content, pos} = input
  content(pos)
end

component Fx()
  Box { effect = Shader(fade, {}, {margin = 12px}) }
end
";

#[test]
fn a_record_pattern_that_binds_content_samples_the_picture() {
    let p = program("record_pattern", RECORD_PATTERN);
    let shader = only(&p);
    let text = generate(&p, &shader).expect("the subset holds");
    assert!(text.contains("content(v3)"), "{text}");
    assert!(text.contains("in.pos") && !text.contains("in.content"), "{text}");
    check(&text, &shader, &p).expect("naga accepts the text");
}

/// A `match` on the input that names `content` binds the picture and calls it.
const MATCH_PATTERN: &str = "fn fade(input)
  match input
    {content} => content(input.pos)
  end
end

component Fx()
  Box { effect = Shader(fade, {}, {margin = 12px}) }
end
";

#[test]
fn a_match_on_the_input_that_binds_content_samples_the_picture() {
    let p = program("match_pattern", MATCH_PATTERN);
    let shader = only(&p);
    let text = generate(&p, &shader).expect("the subset holds");
    assert!(text.contains("content("), "{text}");
    assert!(!text.contains("in.content"), "{text}");
    check(&text, &shader, &p).expect("naga accepts the text");
}

/// A `var` that holds a function value and is assigned one is refused on the GPU: `content` is no value that can be
/// assigned. The check is by name, not by a panic.
const VAR_CONTENT: &str = "fn fade(input)
  var f = input.content
  f = input.content
  f(input.pos)
end

component Fx()
  Box { effect = Shader(fade, {}, {margin = 12px}) }
end
";

#[test]
fn a_var_of_a_function_value_that_is_assigned_is_refused_with_e0346() {
    let p = program("var_content", VAR_CONTENT);
    let shader = only(&p);
    let refusals = generate(&p, &shader).expect_err("a function value is not assigned on the GPU");
    assert!(refusals.iter().all(|r| r.code == "E0346"), "{refusals:?}");
    assert!(refusals.iter().any(|r| r.message.contains("assigned")), "{refusals:?}");
}

/// A record whose only member is `content` has no WGSL value: it is handed to a helper with no parameter and no
/// argument, and naga accepts the text The helper calls the picture through the record's field.
const ONLY_CONTENT: &str = "fn sample(r, pos)
  r.f(pos)
end

fn fade(input)
  sample({f = input.content}, input.pos)
end

component Fx()
  Box { effect = Shader(fade, {}, {margin = 12px}) }
end
";

#[test]
fn a_record_whose_only_member_is_content_is_no_value_and_naga_accepts_it() {
    let p = program("only_content", ONLY_CONTENT);
    let shader = only(&p);
    let text = generate(&p, &shader).expect("the subset holds");
    assert!(text.contains("_sample(v1: vec2f) -> vec4f {"), "{text}");
    assert!(!text.contains("f_unused"), "{text}");
    check(&text, &shader, &p).expect("naga accepts the text");
}

/// A helper that returns a function value is refused on the GPU with E0346, and so is every path to a value that has
/// no WGSL form.: no path may reach the `expect` of `generate`.
const RETURNS_CONTENT: &str = "fn get(input)
  input.content
end

fn fade(input)
  get(input)(input.pos)
end

component Fx()
  Box { effect = Shader(fade, {}, {margin = 12px}) }
end
";

#[test]
fn a_helper_that_returns_a_function_value_is_refused_with_e0346() {
    let p = program("returns_content", RETURNS_CONTENT);
    let shader = only(&p);
    let refusals = generate(&p, &shader).expect_err("a helper cannot return `content`");
    assert!(refusals.iter().all(|r| r.code == "E0346"), "{refusals:?}");
    assert!(!refusals.is_empty());
}

/// A refused function value in a `let` does not end the block: a later violation in the same function is reported too.
const LET_THEN_ARRAY: &str = "fn fade(input)
  let f = fn(q) vec4(#ff0000ff) end
  let xs = [1.0, 2.0]
  input.content(input.pos) * 0.5
end

component Fx()
  Box { effect = Shader(fade, {}, {margin = 12px}) }
end
";

#[test]
fn a_refused_function_value_in_a_let_does_not_hide_later_refusals() {
    let p = program("let_then_array", LET_THEN_ARRAY);
    let shader = only(&p);
    let refusals = generate(&p, &shader).expect_err("the closure and the array are both refused");
    assert!(refusals.iter().all(|r| r.code == "E0346"), "{refusals:?}");
    assert!(refusals.len() >= 2, "both places are reported: {refusals:?}");
}

/// The WGSL of a paint whose body is `body`, checked by naga; or its refusals.
fn paint_of(tag: &str, body: &str) -> Result<String, Vec<Refusal>> {
    let src = format!("fn s(input)\n  {body}\nend\n\ncomponent S()\n  Box {{ paint = [Shader(s)] }}\nend\n");
    let p = program(tag, &src);
    let shader = only(&p);
    let text = generate(&p, &shader)?;
    check(&text, &shader, &p).unwrap_or_else(|r| panic!("naga accepts `{body}`: {}\n{text}", r.message));
    Ok(text)
}

/// `x / 0` is `x` on the GPU and `x % 0` is `0`; naga refuses both when it can see the zero, also through a `let`.
#[test]
fn an_int_division_by_a_zero_that_naga_sees_is_accepted() {
    for body in [
        "vec4(float(int(input.pos.x) / 0), 0.0, 0.0, 1.0)",
        "vec4(float(int(input.pos.x) % 0), 0.0, 0.0, 1.0)",
        "let z = 0\n  vec4(float(int(input.pos.x) / z), 0.0, 0.0, 1.0)",
        "var z = 0\n  vec4(float(5 % z), 0.0, 0.0, 1.0)",
    ] {
        paint_of("int_zero", body).expect("the subset holds");
    }
}

/// The smallest `i32` is written as a minus before a literal that has no place in 32 bits.
#[test]
fn the_smallest_int_is_in_the_subset_and_the_next_one_is_not() {
    let text = paint_of("smallest", "vec4(float(-2147483648), 0.0, 0.0, 1.0)").expect("it fits in 32 bits");
    assert!(text.contains("(-2147483647i - 1i)"), "{text}");
    for body in ["vec4(float(-2147483649), 0.0, 0.0, 1.0)", "vec4(float(2147483648), 0.0, 0.0, 1.0)"] {
        let refusals = paint_of("too_small", body).expect_err("it does not fit in 32 bits");
        assert_eq!(refusals[0].code, "E0346");
    }
}

/// A float literal that is finite in 64 bits and not in 32 is refused as an int is, not left to naga (E0026).
#[test]
fn a_float_literal_outside_32_bits_is_refused_with_e0346() {
    let refusals = paint_of("huge", "vec4(1e39, 0.0, 0.0, 1.0)").expect_err("it does not fit in 32 bits");
    assert_eq!(refusals[0].code, "E0346");
    assert_eq!(refusals[0].message, "a float literal outside 32 bits cannot run on the GPU");
}

/// A shader pays for what it reaches: no component, and of the top-level lets only the ones it reads (#198).
#[test]
fn a_shader_makes_instances_of_what_it_reaches_only() {
    let src = "let half = 0.5
let other = 0.25

fn s(input)
  vec4(half, 0.0, 0.0, 1.0)
end

component Unused()
  Box { opacity = other }
end

component S()
  Box { paint = [Shader(s)] }
end
";
    let p = program("reached", src);
    let shader = only(&p);
    let mono = monomorphize_shader(&p, shader.function, &shader.callee, crate::mono::dynamic_functions(&p));
    let names: Vec<&str> = mono.instances.iter().map(|i| i.func.name.as_str()).collect();
    assert_eq!(names.len(), 2, "the shader and `half`: {names:?}");
    let text = generate(&p, &shader).expect("the subset holds");
    check(&text, &shader, &p).expect("naga accepts the text");
}
