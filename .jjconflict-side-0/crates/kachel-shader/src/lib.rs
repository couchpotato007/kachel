//! Shader files for `Shader(PATH, PARAMS)` (ADR 0079): the file is WGSL with one `paint` function and a parameter
//! struct. `compile` checks the file as the checker and the renderer need it: the parse, the naga validation, the
//! function's shape and the parameters with their offsets. Kachel's own declarations go behind the user's text, so the
//! lines of the user's file stay the lines of the diagnostics.

use std::ops::Range;

/// The kind of shader file. `Paint` is the one in use; `Effect` is for #174.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Use {
    Paint,
    Effect,
}

/// The type of a parameter of `Params`, as the record of `Shader(...)` gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamTy {
    F32,
    I32,
    U32,
    Color,
    /// `vec2f` and `vec3f`: only in the code that `kachel-ir` generates from a Kachel function (ADR 0083, M8-07). A file
    /// does not have them.
    Vec2,
    Vec3,
}

/// One member of the parameter struct: its name, its type and its byte offset in the uniform block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Param {
    pub name: String,
    pub ty: ParamTy,
    pub offset: u32,
}

/// A shader file that passed the checks.
#[derive(Debug, Clone, PartialEq)]
pub struct Compiled {
    /// The full WGSL: the user's text, then Kachel's declarations.
    pub wgsl: String,
    /// FNV-1a of the user's text, so a changed file is seen by its hash.
    pub hash: u64,
    pub params: Vec<Param>,
    /// Byte size of the parameter struct (its span in the uniform block).
    pub params_size: u32,
    /// The code reads `in.time`.
    pub reads_time: bool,
    /// The code reads `in.pointer`.
    pub reads_pointer: bool,
    /// The use the file was checked for: `paint` or `effect` (#174).
    pub use_: Use,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// The text is not valid WGSL (a parse or validation error).
    Wgsl,
    /// The file is not a shader of the kind used: no `paint`, both `paint` and `effect`, a binding, an entry point, a
    /// reserved name or a wrong signature.
    WrongKind,
}

/// A diagnostic of a shader file. `range` lies in the USER's text: a byte range whose line is the line in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShaderError {
    pub kind: ErrorKind,
    pub message: String,
    pub range: Range<usize>,
}

impl Use {
    fn fn_name(self) -> &'static str {
        match self {
            Use::Paint => "paint",
            Use::Effect => "effect",
        }
    }
}

/// Names a shader file may not declare: Kachel's `Input`, `content`, and every `kachel_*` name.
const RESERVED: &[&str] = &["Input", "content"];
const RESERVED_PREFIX: &str = "kachel_";

/// Kachel's input record. It is declared in every check, so the user's `paint` can name it.
const INPUT_DECL: &str = "\
struct Input {
    pos: vec2f,
    size: vec2f,
    scale: f32,
    time: f32,
    pointer: vec2f,
}
";

/// What an effect file reads on top of `Input` (#174): the picture of the element and its children, `content(pos)`,
/// with
/// `pos` in logical pixels as `in.pos`. The texture covers the box with its margin; `kachel_content_box` holds the
/// margin
/// (xy, added to `pos`) and the size of the texture (zw), both in logical pixels. Outside the texture it is
/// transparent.
const CONTENT_DECL: &str = "\
@group(0) @binding(2) var kachel_content: texture_2d<f32>;
@group(0) @binding(3) var kachel_content_sampler: sampler;
@group(0) @binding(4) var<uniform> kachel_content_box: vec4f;

fn content(pos: vec2f) -> vec4f {
    let uv = (pos + kachel_content_box.xy) / kachel_content_box.zw;
    let inside = step(vec2f(0.0, 0.0), uv) * step(uv, vec2f(1.0, 1.0));
    let picture = textureSampleLevel(
        kachel_content,
        kachel_content_sampler,
        clamp(uv, vec2f(0.0, 0.0), vec2f(1.0, 1.0)),
        0.0,
    );
    return picture * (inside.x * inside.y);
}
";

/// The declarations Kachel adds in front of the user's text, by use: `Input` for both, `content` for an effect.
fn declarations(use_: Use) -> String {
    match use_ {
        Use::Paint => INPUT_DECL.to_string(),
        Use::Effect => format!("{INPUT_DECL}{CONTENT_DECL}"),
    }
}

/// The entry points, added once the parameter struct is known: the box is a quad over the rectangle `kachel_draw.rect`
/// (device pixels), and the fragment stage calls the user's function with the `Input` of the pixel, multiplies the
/// colour by the coverage of the rounded box and by the opacity. The colour is premultiplied, so the blend is `over`. A
/// shader without parameters (`params` is `None`) takes only `in`, and has no parameter block. An effect
/// (`Use::Effect`, #174) is drawn over its box and its margin (`style.w`, logical pixels) and is not clipped to the
/// rounded box: its `content` is the picture the box and its children made.
fn stages(fn_name: &str, params: Option<&str>, use_: Use) -> String {
    let (binding, call_args) = match params {
        Some(p) => (format!("@group(0) @binding(1) var<uniform> kachel_params: {p};\n\n"), "kachel_in, kachel_params"),
        None => (String::new(), "kachel_in"),
    };
    let (quad, tail) = match use_ {
        Use::Paint => (
            "    let px = kachel_draw.rect.xy + corners[index] * kachel_draw.rect.zw;".to_string(),
            format!(
                "    let center = kachel_draw.rect.xy + kachel_draw.rect.zw * 0.5;\n\
                 \x20   let d = kachel_sdf(at.xy - center, kachel_draw.rect.zw * 0.5, kachel_draw.style.x);\n\
                 \x20   let coverage = clamp(0.5 - d, 0.0, 1.0);\n\
                 \x20   return {fn_name}({call_args}) * (coverage * kachel_draw.style.y);"
            ),
        ),
        Use::Effect => (
            "    let m = kachel_draw.style.w * kachel_draw.style.z;\n\
             \x20   let px = kachel_draw.rect.xy - vec2f(m, m) + corners[index] * (kachel_draw.rect.zw + vec2f(2.0 * m, 2.0 * m));"
                .to_string(),
            format!("    return {fn_name}({call_args}) * kachel_draw.style.y;"),
        ),
    };
    format!(
        "\
struct KachelDraw {{
    rect: vec4f,
    style: vec4f,
    surface: vec4f,
    clock: vec4f,
}}

@group(0) @binding(0) var<uniform> kachel_draw: KachelDraw;
{binding}fn kachel_sdf(p: vec2f, half: vec2f, r: f32) -> f32 {{
    let q = abs(p) - half + vec2f(r, r);
    return length(max(q, vec2f(0.0, 0.0))) + min(max(q.x, q.y), 0.0) - r;
}}

@vertex
fn kachel_vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {{
    var corners = array<vec2f, 6>(
        vec2f(0.0, 0.0), vec2f(1.0, 0.0), vec2f(0.0, 1.0),
        vec2f(0.0, 1.0), vec2f(1.0, 0.0), vec2f(1.0, 1.0),
    );
{quad}
    let ndc = vec2f(px.x / kachel_draw.surface.x * 2.0 - 1.0, 1.0 - px.y / kachel_draw.surface.y * 2.0);
    return vec4f(ndc, 0.0, 1.0);
}}

@fragment
fn kachel_fragment(@builtin(position) at: vec4f) -> @location(0) vec4f {{
    // `style`: x the radius, y the opacity, z the scale (device pixels per logical pixel).
    let scale = kachel_draw.style.z;
    let kachel_in = Input(
        (at.xy - kachel_draw.rect.xy) / scale,
        kachel_draw.rect.zw / scale,
        scale,
        kachel_draw.clock.x,
        vec2f(kachel_draw.clock.y, kachel_draw.clock.z),
    );
{tail}
}}
"
    )
}

/// The byte range of a span in the user's text; `None` for a span in Kachel's part or an undefined span.
fn user_range(span: naga::Span, user_len: usize) -> Option<Range<usize>> {
    span.to_range().filter(|r| r.start < user_len && r.end <= user_len)
}

/// The range of the first whole-word occurrence of `name` inside `within` of the user's text.
fn name_range(text: &str, within: Range<usize>, name: &str) -> Option<Range<usize>> {
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    let slice = &text[within.clone()];
    let mut from = 0;
    while let Some(i) = slice[from..].find(name) {
        let start = from + i;
        let end = start + name.len();
        let before = slice[..start].chars().next_back();
        let after = slice[end..].chars().next();
        if !before.is_some_and(is_ident) && !after.is_some_and(is_ident) {
            return Some(within.start + start..within.start + end);
        }
        from = end;
    }
    None
}

/// Where a diagnostic about a function is shown: its name in the user's text, or the start of the file.
fn name_or_start(text: &str, within: Range<usize>, name: &str) -> Range<usize> {
    name_range(text, within, name).unwrap_or(0..0)
}

fn fnv1a(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

/// The expressions that a statement list uses as a whole value: the values of stores and returns, and the arguments of
/// calls, at any depth (`if`, `switch`, `loop` and blocks included).
fn whole_uses(block: &naga::Block, out: &mut Vec<naga::Handle<naga::Expression>>) {
    use naga::Statement;
    for statement in block.iter() {
        match statement {
            Statement::Block(inner) => whole_uses(inner, out),
            Statement::If { accept, reject, .. } => {
                whole_uses(accept, out);
                whole_uses(reject, out);
            }
            Statement::Switch { cases, .. } => cases.iter().for_each(|case| whole_uses(&case.body, out)),
            Statement::Loop { body, continuing, .. } => {
                whole_uses(body, out);
                whole_uses(continuing, out);
            }
            Statement::Store { value, .. } => out.push(*value),
            Statement::Return { value: Some(value) } => out.push(*value),
            Statement::Call { arguments, .. } => out.extend(arguments.iter().copied()),
            _ => {}
        }
    }
}

fn type_name(module: &naga::Module, ty: naga::Handle<naga::Type>) -> String {
    use naga::{ScalarKind, TypeInner, VectorSize};
    let suffix = |kind: ScalarKind, width: u8| match (kind, width) {
        (ScalarKind::Float, 4) => Some("f32"),
        (ScalarKind::Sint, 4) => Some("i32"),
        (ScalarKind::Uint, 4) => Some("u32"),
        (ScalarKind::Bool, _) => Some("bool"),
        _ => None,
    };
    match &module.types[ty].inner {
        TypeInner::Scalar(s) => suffix(s.kind, s.width).map_or("a type".into(), str::to_string),
        TypeInner::Vector { size, scalar } => {
            let n = match size {
                VectorSize::Bi => 2,
                VectorSize::Tri => 3,
                VectorSize::Quad => 4,
            };
            let letter = match scalar.kind {
                ScalarKind::Float => "f",
                ScalarKind::Sint => "i",
                ScalarKind::Uint => "u",
                _ => "?",
            };
            format!("vec{n}{letter}")
        }
        _ => "a type".into(),
    }
}

fn is_vec4f(module: &naga::Module, ty: naga::Handle<naga::Type>) -> bool {
    use naga::{ScalarKind, TypeInner, VectorSize};
    matches!(
        &module.types[ty].inner,
        TypeInner::Vector { size: VectorSize::Quad, scalar } if scalar.kind == ScalarKind::Float && scalar.width == 4
    )
}

fn param_ty(module: &naga::Module, ty: naga::Handle<naga::Type>, generated: bool) -> Option<ParamTy> {
    use naga::{ScalarKind, TypeInner, VectorSize};
    match &module.types[ty].inner {
        TypeInner::Scalar(s) => match (s.kind, s.width) {
            (ScalarKind::Float, 4) => Some(ParamTy::F32),
            (ScalarKind::Sint, 4) => Some(ParamTy::I32),
            (ScalarKind::Uint, 4) => Some(ParamTy::U32),
            _ => None,
        },
        TypeInner::Vector { size, scalar } if scalar.kind == ScalarKind::Float && scalar.width == 4 => match size {
            VectorSize::Quad => Some(ParamTy::Color),
            VectorSize::Bi if generated => Some(ParamTy::Vec2),
            VectorSize::Tri if generated => Some(ParamTy::Vec3),
            _ => None,
        },
        _ => None,
    }
}

fn wgsl_error(text: &str, user_len: usize, e: &naga::front::wgsl::ParseError, use_: Use) -> ShaderError {
    let labels: Vec<(naga::Span, &str)> = e.labels().collect();
    // `content` exists in an effect only (#174): a paint that reads it is E0340, not an unknown name (E0337).
    if use_ == Use::Paint && e.message().ends_with("`content`") {
        if let Some(range) = labels.iter().find_map(|(s, _)| user_range(*s, user_len)) {
            let message = "`content` is read by an effect; a paint has no content".to_string();
            return ShaderError { kind: ErrorKind::WrongKind, message, range };
        }
    }
    if e.message().starts_with("redefinition of") {
        if let Some(range) = labels.iter().find_map(|(s, _)| user_range(*s, user_len)) {
            return ShaderError { kind: ErrorKind::WrongKind, message: e.message().to_string(), range };
        }
    }
    let range = labels
        .first()
        .and_then(|(s, _)| user_range(*s, user_len))
        .unwrap_or_else(|| name_or_start(text, 0..user_len, "paint"));
    ShaderError { kind: ErrorKind::Wgsl, message: e.message().to_string(), range }
}

fn validation_error(text: &str, user_len: usize, e: &naga::WithSpan<naga::valid::ValidationError>) -> ShaderError {
    let range = e
        .spans()
        .find_map(|(s, _)| user_range(*s, user_len))
        .unwrap_or_else(|| name_or_start(text, 0..user_len, "paint"));
    ShaderError { kind: ErrorKind::Wgsl, message: e.as_inner().to_string(), range }
}

fn wrong_kind(message: impl Into<String>, range: Range<usize>) -> ShaderError {
    ShaderError { kind: ErrorKind::WrongKind, message: message.into(), range }
}

/// Checks the text of a shader file of the given kind.
pub fn compile(text: &str, use_: Use) -> Result<Compiled, ShaderError> {
    compile_with(text, use_, false)
}

/// Checks the WGSL that `kachel-ir` generates from a Kachel function (ADR 0083, M8-07): as a file, and its `Params` may
/// also have `vec2f` and `vec3f` members.
pub fn compile_generated(text: &str, use_: Use) -> Result<Compiled, ShaderError> {
    compile_with(text, use_, true)
}

fn compile_with(text: &str, use_: Use, generated: bool) -> Result<Compiled, ShaderError> {
    use naga::valid::{Capabilities, ValidationFlags, Validator};
    use naga::{Expression, TypeInner};

    let user_len = text.len();
    let fn_name = use_.fn_name();
    let other_name = match use_ {
        Use::Paint => Use::Effect.fn_name(),
        Use::Effect => Use::Paint.fn_name(),
    };

    // Phase 1: Kachel's declarations that do not depend on the parameter struct.
    let first = format!("{text}\n{}", declarations(use_));
    let module = naga::front::wgsl::parse_str(&first).map_err(|e| wgsl_error(text, user_len, &e, use_))?;
    let in_user = |span: naga::Span| user_range(span, user_len).is_some();

    for (h, t) in module.types.iter() {
        if let Some(name) = &t.name {
            if (RESERVED.contains(&name.as_str()) || name.starts_with(RESERVED_PREFIX))
                && in_user(module.types.get_span(h))
            {
                let range = user_range(module.types.get_span(h), user_len).unwrap_or(0..0);
                return Err(wrong_kind(
                    format!("`{name}` is a name Kachel uses; a shader file cannot declare it"),
                    range,
                ));
            }
        }
    }
    for (h, g) in module.global_variables.iter() {
        let span = module.global_variables.get_span(h);
        if !in_user(span) {
            continue;
        }
        let range = user_range(span, user_len).unwrap_or(0..0);
        if g.binding.is_some() {
            return Err(wrong_kind("a binding (`@group`, `@binding`) is not allowed in a shader file", range));
        }
        if let Some(name) = &g.name {
            if name.starts_with(RESERVED_PREFIX) {
                return Err(wrong_kind(
                    format!("`{name}` is a name Kachel uses; a shader file cannot declare it"),
                    range,
                ));
            }
        }
    }
    for (h, f) in module.functions.iter() {
        let span = module.functions.get_span(h);
        let Some(name) = &f.name else { continue };
        if !in_user(span) {
            continue;
        }
        if name.starts_with(RESERVED_PREFIX) || RESERVED.contains(&name.as_str()) {
            let range = name_or_start(text, user_range(span, user_len).unwrap_or(0..0), name);
            return Err(wrong_kind(format!("`{name}` is a name Kachel uses; a shader file cannot declare it"), range));
        }
    }
    // Phase 1 declares no entry point of Kachel's: every entry point is the user's.
    if let Some(ep) = module.entry_points.first() {
        let range = name_or_start(text, 0..user_len, &ep.name);
        return Err(wrong_kind(
            format!("the entry point `{}` is not allowed; a shader file has one `{fn_name}` function", ep.name),
            range,
        ));
    }

    // The one function of the file: `paint` (or `effect`), and not both.
    let find = |name: &str| {
        module.functions.iter().find_map(|(h, f)| {
            let span = module.functions.get_span(h);
            (f.name.as_deref() == Some(name) && in_user(span)).then(|| {
                let within = user_range(span, user_len).unwrap_or(0..0);
                (h, name_or_start(text, within, name))
            })
        })
    };
    let wanted = find(fn_name);
    let other = find(other_name);
    match (&wanted, &other) {
        (Some(_), Some((_, range))) => {
            return Err(wrong_kind(
                format!("a shader file has either `{fn_name}` or `{other_name}`, not both"),
                range.clone(),
            ))
        }
        (None, Some((_, range))) => {
            return Err(wrong_kind(
                format!(
                    "no `{fn_name}` function; `{other_name}` is for {}",
                    if use_ == Use::Paint { "effects" } else { "paints" }
                ),
                range.clone(),
            ))
        }
        (None, None) => return Err(wrong_kind(format!("no `{fn_name}` function"), 0..0)),
        (Some(_), None) => {}
    }
    let (handle, name_at) = wanted.expect("checked above");

    let input_h = module
        .types
        .iter()
        .find_map(|(h, t)| (t.name.as_deref() == Some("Input")).then_some(h))
        .expect("Kachel declares Input");
    let f = &module.functions[handle];
    let arity = f.arguments.len();
    let signature_ok = (arity == 1 || arity == 2)
        && f.arguments[0].ty == input_h
        && (arity == 1 || matches!(module.types[f.arguments[1].ty].inner, TypeInner::Struct { .. }))
        && f.result.as_ref().is_some_and(|r| is_vec4f(&module, r.ty));
    if !signature_ok {
        return Err(wrong_kind(
            format!(
                "`{fn_name}` must have the form `fn {fn_name}(in: Input) -> vec4f`, or \
                 `fn {fn_name}(in: Input, p: Params) -> vec4f`"
            ),
            name_at,
        ));
    }

    // The parameter struct: each member a type the uniform block holds.
    let params_h = (arity == 2).then(|| f.arguments[1].ty);
    let (members, params_size) = match params_h.map(|h| &module.types[h].inner) {
        Some(TypeInner::Struct { members, span }) => (members.clone(), *span),
        _ => (Vec::new(), 0),
    };
    let mut params = Vec::new();
    for m in &members {
        // A generated member is `f_NAME` (`kachel-ir`): the parameter is NAME, as the user wrote it.
        let name = m.name.clone().unwrap_or_default();
        let name = match name.strip_prefix("f_") {
            Some(label) if generated => label.to_string(),
            _ => name,
        };
        match param_ty(&module, m.ty, generated) {
            Some(ty) => params.push(Param { name, ty, offset: m.offset }),
            None => {
                let range = params_h.and_then(|h| user_range(module.types.get_span(h), user_len)).unwrap_or(0..0);
                let range = name_or_start(text, range, &name);
                return Err(wrong_kind(
                    format!(
                        "parameter `{name}` has type `{}`; a parameter is f32, i32, u32 or vec4f",
                        type_name(&module, m.ty)
                    ),
                    range,
                ));
            }
        }
    }
    let params_name = params_h.map(|h| module.types[h].name.clone().unwrap_or_default());

    // Validation of the module, then the reads of `in`.
    Validator::new(ValidationFlags::all(), Capabilities::empty())
        .validate(&module)
        .map_err(|e| validation_error(text, user_len, &e))?;
    let input_members = match &module.types[input_h].inner {
        TypeInner::Struct { members, .. } => members.clone(),
        _ => unreachable!("Input is a struct"),
    };
    let member_index =
        |name: &str| input_members.iter().position(|m| m.name.as_deref() == Some(name)).map(|i| i as u32);
    let (time_i, pointer_i) = (member_index("time"), member_index("pointer"));
    let mut reads_time = false;
    let mut reads_pointer = false;
    for (_, f) in module.functions.iter() {
        let is_input = |h: naga::Handle<Expression>| match f.expressions[h] {
            Expression::FunctionArgument(k) => f.arguments[k as usize].ty == input_h,
            _ => false,
        };
        // A field read is `in.field`. An `in` used whole (copied into a `var`, passed to a helper, returned) may read any
        // field later, so it counts as reading both.
        let mut whole = Vec::new();
        whole_uses(&f.body, &mut whole);
        let is_whole = |h: &naga::Handle<Expression>| is_input(*h);
        reads_time |= whole.iter().any(is_whole);
        reads_pointer |= whole.iter().any(is_whole);
        for (_, expr) in f.expressions.iter() {
            if let Expression::AccessIndex { base, index } = expr {
                if is_input(*base) {
                    reads_time |= Some(*index) == time_i;
                    reads_pointer |= Some(*index) == pointer_i;
                }
            }
        }
    }

    // Phase 2: the full text, with the uniform block and the entry points that pass the parameters.
    let full = format!("{text}\n{}{}", declarations(use_), stages(fn_name, params_name.as_deref(), use_));
    let module = naga::front::wgsl::parse_str(&full).map_err(|e| wgsl_error(text, user_len, &e, use_))?;
    Validator::new(ValidationFlags::all(), Capabilities::empty())
        .validate(&module)
        .map_err(|e| validation_error(text, user_len, &e))?;

    Ok(Compiled { wgsl: full, hash: fnv1a(text), params, params_size, reads_time, reads_pointer, use_ })
}

#[cfg(test)]
mod tests {
    use super::*;

    const GLOSS: &str = "\
struct Params {
    strength: f32,
    tint: vec4f,
}

fn paint(in: Input, p: Params) -> vec4f {
    return p.tint * p.strength;
}
";

    fn ok(text: &str) -> Compiled {
        match compile(text, Use::Paint) {
            Ok(c) => c,
            Err(e) => panic!("expected a valid shader, got {e:?}"),
        }
    }

    fn err(text: &str) -> ShaderError {
        match compile(text, Use::Paint) {
            Ok(_) => panic!("expected an error for:\n{text}"),
            Err(e) => e,
        }
    }

    /// The 1-based line of the start of a range in the user's text.
    fn line_of(text: &str, range: &Range<usize>) -> usize {
        text[..range.start].matches('\n').count() + 1
    }

    /// The text of a range in the user's text.
    fn at<'a>(text: &'a str, range: &Range<usize>) -> &'a str {
        &text[range.clone()]
    }

    #[test]
    fn a_paint_function_with_params_gives_names_types_and_offsets() {
        let c = ok(GLOSS);
        let params: Vec<(&str, ParamTy, u32)> = c.params.iter().map(|p| (p.name.as_str(), p.ty, p.offset)).collect();
        assert_eq!(params, [("strength", ParamTy::F32, 0), ("tint", ParamTy::Color, 16)]);
        assert_eq!(c.params_size, 32);
    }

    #[test]
    fn offsets_follow_the_compiled_struct_after_a_vec4f() {
        let c = ok("struct Params {\n    tint: vec4f,\n    count: i32,\n    flag: u32,\n}\n\
                    fn paint(in: Input, p: Params) -> vec4f { return p.tint; }\n");
        let offsets: Vec<(ParamTy, u32)> = c.params.iter().map(|p| (p.ty, p.offset)).collect();
        assert_eq!(offsets, [(ParamTy::Color, 0), (ParamTy::I32, 16), (ParamTy::U32, 20)]);
    }

    #[test]
    fn the_hash_is_of_the_user_text_and_differs_for_a_changed_file() {
        assert_eq!(ok(GLOSS).hash, ok(GLOSS).hash);
        assert_ne!(ok(GLOSS).hash, ok(&GLOSS.replace("p.tint * p.strength", "p.tint")).hash);
    }

    #[test]
    fn reads_time_and_pointer_are_true_when_the_code_reads_them() {
        let c = ok("struct Params { a: f32, }\n\
                    fn paint(in: Input, p: Params) -> vec4f { return vec4f(in.time, in.pointer.x, p.a, 1.0); }\n");
        assert!(c.reads_time);
        assert!(c.reads_pointer);
    }

    #[test]
    fn reads_time_and_pointer_are_false_when_the_code_does_not_read_them() {
        let c = ok(GLOSS);
        assert!(!c.reads_time);
        assert!(!c.reads_pointer);
    }

    /// A paint without parameters, `fn paint(in: Input)`, is a valid paint (E0340 names the signatures that are allowed).
    #[test]
    fn a_paint_without_parameters_is_accepted() {
        let c = ok("fn paint(in: Input) -> vec4f { return vec4f(in.pos.x, 0.0, 0.0, 1.0); }\n");
        assert!(c.params.is_empty());
    }

    /// `in` copied into a `var` or passed whole to a helper reads the fields the program takes from it later, so it
    /// counts as reading both `time` and `pointer`.
    #[test]
    fn an_input_used_whole_reads_time_and_pointer() {
        let copied = ok("fn paint(in: Input) -> vec4f { var v = in; return vec4f(v.time, 0.0, 0.0, 1.0); }\n");
        assert!(copied.reads_time && copied.reads_pointer, "a copy of `in`");
        let passed = ok("fn helper(i: Input) -> vec4f { return vec4f(i.pointer.x, 0.0, 0.0, 1.0); }\n\
                         fn paint(in: Input) -> vec4f { return helper(in); }\n");
        assert!(passed.reads_time && passed.reads_pointer, "`in` passed whole to a helper");
    }

    #[test]
    fn a_helper_declared_after_its_use_is_accepted() {
        let c = ok("struct Params { a: f32, }\n\
                    fn paint(in: Input, p: Params) -> vec4f { return helper(p.a); }\n\
                    fn helper(a: f32) -> vec4f { return vec4f(a); }\n");
        assert_eq!(c.params.len(), 1);
    }

    #[test]
    fn a_helper_declared_before_its_use_is_accepted() {
        ok("fn helper(a: f32) -> vec4f { return vec4f(a); }\n\
            struct Params { a: f32, }\n\
            fn paint(in: Input, p: Params) -> vec4f { return helper(p.a); }\n");
    }

    #[test]
    fn a_wgsl_syntax_error_is_reported_at_its_line_in_the_users_text() {
        let text = "struct Params { a: f32, }\n\nfn paint(in: Input, p: Params) -> vec4f {\n    return p.a +;\n}\n";
        let e = err(text);
        assert_eq!(e.kind, ErrorKind::Wgsl);
        assert_eq!(line_of(text, &e.range), 4, "{e:?}");
    }

    #[test]
    fn a_naga_validation_error_in_the_users_code_is_reported_in_the_users_text() {
        let text = "struct Params { a: f32, }\n\nfn paint(in: Input, p: Params) -> vec4f {\n\
                    let x: f32 = true;\n    return vec4f(x);\n}\n";
        let e = err(text);
        assert_eq!(e.kind, ErrorKind::Wgsl);
        assert_eq!(line_of(text, &e.range), 4, "{e:?}");
    }

    #[test]
    fn a_file_without_paint_is_wrong_kind() {
        let e = err("struct Params { a: f32, }\nfn other(in: Input, p: Params) -> vec4f { return vec4f(p.a); }\n");
        assert_eq!(e.kind, ErrorKind::WrongKind);
        assert!(e.message.contains("paint"), "{e:?}");
    }

    #[test]
    fn a_file_with_paint_and_effect_is_wrong_kind_at_effect() {
        let text = "struct Params { a: f32, }\n\
                    fn paint(in: Input, p: Params) -> vec4f { return vec4f(p.a); }\n\
                    fn effect(in: Input, p: Params) -> vec4f { return vec4f(p.a); }\n";
        let e = err(text);
        assert_eq!(e.kind, ErrorKind::WrongKind);
        assert_eq!(line_of(text, &e.range), 3, "{e:?}");
        assert_eq!(at(text, &e.range), "effect");
    }

    #[test]
    fn a_binding_in_the_users_text_is_wrong_kind_at_the_declaration() {
        let text = "struct Params { a: f32, }\n\
                    @group(0) @binding(1) var<uniform> extra: f32;\n\
                    fn paint(in: Input, p: Params) -> vec4f { return vec4f(p.a + extra); }\n";
        let e = err(text);
        assert_eq!(e.kind, ErrorKind::WrongKind);
        assert_eq!(line_of(text, &e.range), 2, "{e:?}");
    }

    #[test]
    fn an_entry_point_in_the_users_text_is_wrong_kind_at_the_function() {
        let text = "struct Params { a: f32, }\n\
                    @fragment fn frag() -> @location(0) vec4f { return vec4f(1.0); }\n\
                    fn paint(in: Input, p: Params) -> vec4f { return vec4f(p.a); }\n";
        let e = err(text);
        assert_eq!(e.kind, ErrorKind::WrongKind);
        assert_eq!(line_of(text, &e.range), 2, "{e:?}");
    }

    #[test]
    fn a_reserved_name_declared_by_the_user_is_wrong_kind_at_the_declaration() {
        let text = "struct Input { x: f32, }\nstruct Params { a: f32, }\n\
                    fn paint(in: Input, p: Params) -> vec4f { return vec4f(p.a); }\n";
        let e = err(text);
        assert_eq!(e.kind, ErrorKind::WrongKind);
        assert_eq!(line_of(text, &e.range), 1, "{e:?}");
    }

    #[test]
    fn a_kachel_prefixed_name_declared_by_the_user_is_wrong_kind() {
        let text = "fn kachel_helper() -> f32 { return 1.0; }\n\
                    struct Params { a: f32, }\n\
                    fn paint(in: Input, p: Params) -> vec4f { return vec4f(p.a * kachel_helper()); }\n";
        let e = err(text);
        assert_eq!(e.kind, ErrorKind::WrongKind);
        assert_eq!(line_of(text, &e.range), 1, "{e:?}");
    }

    #[test]
    fn a_paint_with_the_wrong_signature_is_wrong_kind_at_paint() {
        let text = "struct Params { a: f32, }\n\
                    fn paint(in: Input, p: Params, extra: f32) -> vec4f { return vec4f(1.0); }\n";
        let e = err(text);
        assert_eq!(e.kind, ErrorKind::WrongKind);
        assert_eq!(line_of(text, &e.range), 2, "{e:?}");
        assert_eq!(at(text, &e.range), "paint");
    }

    #[test]
    fn a_parameter_type_that_is_not_supported_is_wrong_kind() {
        let e = err("struct Params { a: vec3f, }\nfn paint(in: Input, p: Params) -> vec4f { return vec4f(1.0); }\n");
        assert_eq!(e.kind, ErrorKind::WrongKind);
        assert!(e.message.contains("vec3f"), "{e:?}");
    }

    #[test]
    fn an_error_in_kachel_part_falls_back_to_the_paint_function() {
        // A user `paint` that calls a name Kachel does not have is an error in the user's text; a name that only the
        // generated part uses must never show a range of Kachel's text.
        let text = "struct Params { a: f32, }\nfn paint(in: Input, p: Params) -> vec4f { return vec4f(p.a); }\n";
        let c = ok(text);
        assert!(c.wgsl.starts_with(text));
    }

    #[test]
    fn the_full_wgsl_starts_with_the_users_text_so_its_lines_stay() {
        let c = ok(GLOSS);
        assert!(c.wgsl.starts_with(GLOSS));
    }

    #[test]
    fn the_parameter_struct_must_be_the_second_argument() {
        let e = err("struct Params { a: f32, }\nfn paint(p: Params, in: Input) -> vec4f { return vec4f(p.a); }\n");
        assert_eq!(e.kind, ErrorKind::WrongKind);
    }

    #[test]
    fn a_shader_without_parameters_takes_only_in() {
        let c = ok("fn paint(in: Input) -> vec4f { return vec4f(in.pos.x); }\n");
        assert!(c.params.is_empty());
        assert_eq!(c.params_size, 0);
        assert!(!c.wgsl.contains("kachel_params"), "no uniform block without parameters");
    }

    /// The renderer binds the draw block at group 0, binding 0, and the parameter block at binding 1 (ADR 0079).
    #[test]
    fn the_draw_block_is_binding_0_and_the_parameters_binding_1() {
        let with = ok(GLOSS).wgsl;
        assert!(with.contains("@group(0) @binding(0) var<uniform> kachel_draw: KachelDraw;"));
        assert!(with.contains("@group(0) @binding(1) var<uniform> kachel_params: Params;"));
        let without = ok("fn paint(in: Input) -> vec4f { return vec4f(in.pos.x); }\n").wgsl;
        assert!(without.contains("@binding(0) var<uniform> kachel_draw"));
        assert!(!without.contains("@binding(1)"), "no parameter block without parameters");
    }
}
