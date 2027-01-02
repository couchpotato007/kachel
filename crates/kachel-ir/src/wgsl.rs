//! WGSL from a Kachel function that a `Shader(NAME, PARAMS)` call makes a paint (ADR 0083, M8-07).
//!
//! The function is monomorphised on its own, so the programs of the other stages do not change. Every instance it
//! reaches becomes a WGSL function `kl_N_name`, the functions it calls first. An expression becomes statements: each
//! operand that is not a local or a literal is bound by `let tN`, so the order of evaluation is the one of Kachel. A
//! record is a struct named by number (`KlRecN`), and the paint takes its input and its parameters through the entry
//! `paint(in: Input, p: Params)`, which `kachel-shader` checks like a file. What the subset lacks is refused at the
//! expression (E0346).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use kachel_shader::Use;
use kachel_std::{FloatOp, MathOp, Native};

use crate::mono::{dynamic_functions, monomorphize_shader, Dynamic, MonoProgram};
use crate::{BinOp, Builtin, EnumDef, Expr, ExprKind, FnId, Literal, MatchPat, PathStep, Program, Stmt, Ty};
use kachel_diag::Span;

/// A `Shader(NAME, PARAMS)` call whose shader is a Kachel function (ADR 0083, M8-07): the function, its use, and the
/// parameters the call passes with the types of their values (as the checker has them).
#[derive(Debug, Clone, PartialEq)]
pub struct ShaderFunction {
    /// The name as the paint shows it: `fn NAME`.
    pub name: String,
    pub function: FnId,
    pub use_: Use,
    /// The parameters of the function's `p` with their GPU types, in the record's order.
    pub params: Vec<(String, Ty)>,
    /// The type of the function at the call: the root of its monomorphisation.
    pub callee: Ty,
    /// The first `Shader` call of the function, by file and span: a refusal labels it.
    pub site: Option<(String, Span)>,
}

impl ShaderFunction {
    /// The use as the dumps name it: `paint` or `effect`.
    pub fn use_name(&self) -> &'static str {
        match self.use_ {
            Use::Paint => "paint",
            Use::Effect => "effect",
        }
    }
}

/// The `Shader` call that makes a refused function a shader: the file and span of the call, and the name of
/// the function as written.
#[derive(Debug, Clone, PartialEq)]
pub struct CallSite {
    pub file: String,
    pub span: Span,
    pub function: String,
}

/// Why a Kachel function cannot be a shader: the code (E0346 for the subset, E0026 for WGSL that naga refuses), the
/// file and span of the expression, the message, and the `Shader` call (`site`).
#[derive(Debug, Clone, PartialEq)]
pub struct Refusal {
    pub code: &'static str,
    pub file: String,
    pub span: Span,
    pub message: String,
    pub site: Option<CallSite>,
}

/// The site of a shader function's refusals: its first `Shader` call, with the function's name as written.
fn site_of(shader: &ShaderFunction) -> Option<CallSite> {
    let (file, span) = shader.site.clone()?;
    let function = shader.name.trim_start_matches("fn ").split(" #").next().unwrap_or_default().to_string();
    Some(CallSite { file, span, function })
}

/// The refusals of a shader function with its site, each place once: several calls can reach one place.
fn finish(shader: &ShaderFunction, refusals: Vec<Refusal>) -> Vec<Refusal> {
    let mut out: Vec<Refusal> = Vec::new();
    for mut r in refusals {
        r.site = site_of(shader);
        if !out.contains(&r) {
            out.push(r);
        }
    }
    out
}

/// The WGSL of one shader function, or the refusals that stop it. The text holds what `kachel-shader` does not append:
/// the structs, the functions and the entry `paint`.
pub fn generate(program: &Program, shader: &ShaderFunction) -> Result<String, Vec<Refusal>> {
    generate_with(program, shader, dynamic_functions(program))
}

fn generate_with(program: &Program, shader: &ShaderFunction, dynamic: Dynamic) -> Result<String, Vec<Refusal>> {
    let mono = monomorphize_shader(program, shader.function, &shader.callee, dynamic);
    let Some(&(_, root)) = mono.entries.iter().find(|(f, _)| *f == shader.function) else {
        return Err(Vec::new());
    };
    let body_span = mono.instances[root].func.body.span.clone();
    let mut gen = Gen {
        mono: &mono,
        enums: &program.enums,
        names: BTreeMap::new(),
        visiting: Vec::new(),
        functions: Vec::new(),
        structs: Vec::new(),
        struct_names: BTreeMap::new(),
        refusals: Vec::new(),
        cur: Func::new(String::new(), body_span),
        round: false,
        noise: false,
        pow: false,
        reads: BTreeSet::new(),
        input: match &mono.instances[root].func.ty {
            Ty::Fn(params, _) => params.first().cloned(),
            _ => None,
        },
        vars: BTreeSet::new(),
    };
    let root_name = gen.instance(root, None);
    if !gen.refusals.is_empty() {
        return Err(finish(shader, gen.refusals));
    }
    // A root without a name has no refusal of its own yet: it is refused here, not by a panic.
    let Some(root_name) = root_name else {
        let span = gen.cur.span.clone();
        gen.refuse(&span, "this function cannot run on the GPU".into());
        return Err(finish(shader, gen.refusals));
    };
    let (input, params) = gen.entry_types(root);
    let entry = gen.entry(shader.use_name(), &root_name, &input, params.as_ref());
    let mut text = String::new();
    for s in &gen.structs {
        text.push_str(s);
        text.push('\n');
    }
    if gen.round {
        text.push_str(ROUND);
        text.push('\n');
    }
    if gen.pow {
        text.push_str(POW);
        text.push('\n');
    }
    if gen.noise {
        text.push_str(NOISE);
        text.push('\n');
    }
    for f in &gen.functions {
        text.push_str(f);
        text.push('\n');
    }
    text.push_str(&entry);
    Ok(text)
}

/// `math.noise` (`kachel-rt`, `value_noise`): the same steps in `u32` and `f32`. The corners are the `i32` cell of
/// the place, wrapped to `u32` as the CPU does for values that fit; a place outside the `f32` range or not a number
/// gives 0. The CPU works in `f64`, so the two differ by rounding only (a few 1e-7).
const NOISE: &str = "fn kl_corner_hash(x: u32, y: u32) -> f32 {
    var h = (x * 1597334673u) ^ (y * 3812015801u);
    h = (h ^ (h >> 16u)) * 73244475u;
    h = (h ^ (h >> 16u)) * 73244475u;
    h = h ^ (h >> 16u);
    return f32(h >> 8u) / 16777215.0;
}

fn kl_noise(p: vec2f) -> f32 {
    if (!(abs(p.x) <= 3.4028235e38f && abs(p.y) <= 3.4028235e38f)) {
        return 0.0f;
    }
    let c = floor(p);
    let f = p - c;
    let u = f * f * (3.0f - 2.0f * f);
    let ix = i32(c.x);
    let iy = i32(c.y);
    let x0 = bitcast<u32>(ix);
    let x1 = bitcast<u32>(ix + 1i);
    let y0 = bitcast<u32>(iy);
    let y1 = bitcast<u32>(iy + 1i);
    let a = kl_corner_hash(x0, y0);
    let b = kl_corner_hash(x1, y0);
    let c2 = kl_corner_hash(x0, y1);
    let d = kl_corner_hash(x1, y1);
    let low = a + (b - a) * u.x;
    let high = c2 + (d - c2) * u.x;
    return low + (high - low) * u.y;
}
";

/// `round` of Kachel rounds half away from zero (as Rust does); WGSL's `round` rounds half to even.
const ROUND: &str = "fn kl_round(x: f32) -> f32 {
    let t = trunc(x);
    let d = abs(x - t);
    return t + sign(x) * select(0.0f, 1.0f, d >= 0.5f);
}
";

/// `pow` of Kachel has a value for a negative base with a whole exponent, NaN for any other exponent, and 1 for the
/// exponent 0. WGSL's `pow` is `exp2(y * log2(x))`, which leaves a base of 0 or less to the driver (#198).
const POW: &str = "fn kl_pow(x: f32, y: f32) -> f32 {
    if (y == 0.0f) {
        return 1.0f;
    }
    if (x > 0.0f) {
        return pow(x, y);
    }
    let odd = abs(y) % 2.0f == 1.0f;
    if (x == 0.0f) {
        if (y > 0.0f) {
            return select(0.0f, x, odd);
        }
        return 1.0f / select(abs(x), x, odd);
    }
    if (y != trunc(y)) {
        let zero = x - x;
        return zero / zero;
    }
    let size = pow(-x, y);
    return select(size, -size, odd);
}
";

/// The state of the function being emitted: its lines, its temporaries, its file, and its body's span (where a refusal
/// that has no expression of its own is reported).
struct Func {
    lines: Vec<String>,
    next: usize,
    file: String,
    span: Span,
    /// A function of a package (no file of its own): its refusals are placed at its call, `span`.
    external: bool,
}

impl Func {
    fn new(file: String, span: Span) -> Func {
        Func { lines: Vec::new(), next: 0, file, span, external: false }
    }
}

struct Gen<'a> {
    mono: &'a MonoProgram,
    /// The enums of the program: a variant without payload is its tag, an `i32`.
    enums: &'a [EnumDef],
    /// The WGSL name of each emitted instance.
    names: BTreeMap<usize, String>,
    /// The instances being emitted, the outermost first: a call back into one of them is recursion, and the chain
    /// from it names the cycle.
    visiting: Vec<usize>,
    functions: Vec<String>,
    structs: Vec<String>,
    /// The struct of each record type, by its fields as WGSL types.
    struct_names: BTreeMap<Vec<(String, String)>, String>,
    refusals: Vec<Refusal>,
    cur: Func,
    round: bool,
    /// Whether `math.noise` is used: its helpers are emitted once.
    noise: bool,
    /// Whether `math.pow` is used: its helper is emitted once.
    pow: bool,
    /// The labels of the input record that some emitted code reads: the entry passes only these (ADR 0083, `time` and
    /// `pointer` are read only when a function reads them).
    reads: BTreeSet<String>,
    /// The type of the root's input: a field read of a value of this type is a read of the input.
    input: Option<Ty>,
    /// The slots that the function being emitted assigns: they are `var`s, the other `let`s stay `let`s.
    vars: BTreeSet<usize>,
}

/// The slots that a body assigns (`Stmt::Assign`, and a part of a value with `Stmt::Update`), in any block of the body.
fn assigned_slots(body: &Expr) -> BTreeSet<usize> {
    fn collect(e: &Expr, out: &mut BTreeSet<usize>) {
        if let ExprKind::Block { stmts, .. } = &e.kind {
            for s in stmts {
                if let Stmt::Assign { slot, .. } | Stmt::Update { slot, .. } = s {
                    out.insert(*slot);
                }
            }
        }
        for child in crate::mono::children(e) {
            collect(child, out);
        }
    }
    let mut out = BTreeSet::new();
    collect(body, &mut out);
    out
}

/// Whether a function of this file belongs to a package that Kachel brings along: an intrinsic has no file, the others are
/// in the package's source, which the author of the shader cannot change.
fn of_package(file: &str) -> bool {
    file.is_empty()
        || kachel_std::PACKAGES.iter().any(|p| {
            p.files
                .iter()
                .any(|(name, _)| file.strip_prefix(p.path).is_some_and(|f| f.strip_prefix('/') == Some(*name)))
        })
}

/// A record field is `f_LABEL` in WGSL, so that no label is a keyword.
fn field_name(label: &str) -> String {
    format!("f_{label}")
}

/// The float literal of an `f32`: all the digits it needs, with the `f` suffix. `None` for a value that is not finite in
/// 32 bits.
fn float_text(v: f64) -> Option<String> {
    let v = v as f32;
    v.is_finite().then(|| format!("{v:?}f"))
}

/// The literal of an `i32`. WGSL has no literal for the smallest one.
fn int_text(v: i32) -> String {
    if v == i32::MIN {
        "(-2147483647i - 1i)".into()
    } else {
        format!("{v}i")
    }
}

/// Whether the body of a loop can leave it: a `break` of this loop, or a `return` anywhere in it.
fn leaves(e: &Expr, own_loop: bool) -> bool {
    if let ExprKind::Block { stmts, .. } = &e.kind {
        if stmts.iter().any(|s| matches!(s, Stmt::Return(_)) || own_loop && matches!(s, Stmt::Break)) {
            return true;
        }
    }
    let own_loop = own_loop && !matches!(e.kind, ExprKind::While { .. } | ExprKind::For { .. });
    crate::mono::children(e).into_iter().any(|child| leaves(child, own_loop))
}

/// Whether an expression is a literal, which naga folds when all operands are literals.
fn is_literal(e: &Expr) -> bool {
    matches!(
        e.kind,
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Length(_) | ExprKind::Bool(_) | ExprKind::Color(_)
    )
}

/// Whether a value of this type has no WGSL value at all: a function value (`content`), or a record or tuple whose
/// members all are such values. WGSL has no empty struct, so such a value is dropped like `content`: no parameter,
/// no binding, no argument (ADR 0083, point 5).
fn no_value(ty: &Ty) -> bool {
    match ty {
        Ty::Fn(..) => true,
        Ty::Record(fields, _) => !fields.is_empty() && fields.iter().all(|(_, t)| no_value(t)),
        Ty::Tuple(items) => !items.is_empty() && items.iter().all(no_value),
        _ => false,
    }
}

/// The zero of a type of the input: a value that is not read.
fn zero(t: &Ty) -> String {
    match t {
        Ty::Vec(n) => format!("vec{n}f({})", vec!["0.0f"; usize::from(*n)].join(", ")),
        _ => "0.0f".into(),
    }
}

/// The colour as WGSL: premultiplied by its alpha, each component from 0 to 1 (ADR 0084 and `value_ops::premultiplied`).
fn premultiplied(c: [u8; 4]) -> String {
    let a = f64::from(c[3]) / 255.0;
    let p = [f64::from(c[0]) / 255.0 * a, f64::from(c[1]) / 255.0 * a, f64::from(c[2]) / 255.0 * a, a];
    let parts: Vec<String> = p.iter().map(|v| format!("{:?}f", *v as f32)).collect();
    format!("vec4f({})", parts.join(", "))
}

/// What an expression that is not in the subset is, for the message: `X cannot run on the GPU`.
fn not_in_subset(kind: &ExprKind) -> &'static str {
    match kind {
        ExprKind::Str(_) => "a string",
        ExprKind::Array(_) | ExprKind::Index { .. } => "an array",
        ExprKind::Tuple(_) | ExprKind::TupleItem { .. } => "a tuple",
        ExprKind::Variant { .. } => "an enum value",
        ExprKind::Lambda { .. } | ExprKind::LambdaInstance { .. } => "a closure",
        ExprKind::While { .. } => "`while`",
        ExprKind::For { .. } => "`for`",
        ExprKind::Match { .. } => "`match`",
        ExprKind::Try { .. } => "`try`",
        ExprKind::Assert { .. } => "`assert`",
        ExprKind::Global(_) => "a top-level `let`",
        ExprKind::Builtin(_) => "a built-in function",
        ExprKind::InterpCall { .. } => "a recursion whose types grow",
        ExprKind::RecordUpdate { .. } => "a record update",
        ExprKind::Element { .. } | ExprKind::Children(_) => "an element",
        ExprKind::Signal(_) | ExprKind::NewState { .. } | ExprKind::NewDerived { .. } => "a state or a derived value",
        ExprKind::JsonDecode { .. } => "`json.decode`",
        _ => "this expression",
    }
}

impl Gen<'_> {
    fn push(&mut self, line: String) {
        self.cur.lines.push(line);
    }

    fn temp(&mut self) -> String {
        self.cur.next += 1;
        format!("t{}", self.cur.next)
    }

    /// Binds a value to a new `let`, so that every operand is a name or a literal.
    fn bind(&mut self, text: String) -> String {
        let t = self.temp();
        self.push(format!("let {t} = {text};"));
        t
    }

    fn refuse(&mut self, span: &Span, message: String) -> Option<String> {
        // The span of an expression of a package is a place in its file: the refusal is placed at the call instead.
        let span = if self.cur.external { self.cur.span.clone() } else { span.clone() };
        // One refusal per place: the read of package state is a handle and a signal at the same span.
        if !self.refusals.iter().any(|r| r.file == self.cur.file && r.span == span) {
            self.refusals.push(Refusal { code: "E0346", file: self.cur.file.clone(), span, message, site: None });
        }
        None
    }

    /// The WGSL type of a Kachel type in the subset, or `None` for a type that cannot run on the GPU.
    fn wgsl_ty(&mut self, ty: &Ty) -> Option<String> {
        Some(match ty {
            Ty::Float | Ty::Length => "f32".into(),
            Ty::Int => "i32".into(),
            Ty::Bool => "bool".into(),
            Ty::Color => "vec4f".into(),
            Ty::Vec(n) => format!("vec{n}f"),
            Ty::Record(..) | Ty::Tuple(..) if no_value(ty) => return None,
            Ty::Record(fields, _) => {
                let mut typed = Vec::new();
                for (label, t) in fields {
                    // A function value is `content`, which has no field in the struct (ADR 0083, point 5).
                    if no_value(t) {
                        continue;
                    }
                    typed.push((field_name(label), self.wgsl_ty(t)?));
                }
                self.struct_of(typed)
            }
            Ty::Tuple(items) => {
                let mut typed = Vec::new();
                for (i, t) in items.iter().enumerate() {
                    // A function value is `content`: its item has no member, and the other items keep their index.
                    if no_value(t) {
                        continue;
                    }
                    typed.push((format!("f{i}"), self.wgsl_ty(t)?));
                }
                self.struct_of(typed)
            }
            Ty::Enum { id, .. } if self.payload_free(*id) => "i32".into(),
            _ => return None,
        })
    }

    /// Whether the enum with this global id has no payload in any variant: its values are their tags.
    fn payload_free(&self, id: usize) -> bool {
        self.enums.iter().any(|d| d.id == id)
            && self.enums.iter().filter(|d| d.id == id).all(|d| d.variants.iter().all(|(_, p)| p.is_empty()))
    }

    /// The struct with these fields (WGSL names and types), declared once. An empty record has one filler field, so
    /// that WGSL has a struct for it.
    fn struct_of(&mut self, mut fields: Vec<(String, String)>) -> String {
        if fields.is_empty() {
            fields.push(("f_unused".into(), "f32".into()));
        }
        if let Some(name) = self.struct_names.get(&fields) {
            return name.clone();
        }
        let name = format!("KlRec{}", self.struct_names.len() + 1);
        let body: Vec<String> = fields.iter().map(|(n, t)| format!("    {n}: {t},")).collect();
        self.structs.push(format!("struct {name} {{\n{}\n}}\n", body.join("\n")));
        self.struct_names.insert(fields, name.clone());
        name
    }

    /// The values of a constructor of a record: an empty record is built from its filler.
    fn ctor(&mut self, ty: &Ty, values: Vec<String>) -> Option<String> {
        let name = self.wgsl_ty(ty)?;
        let values = if values.is_empty() { vec!["0.0f".to_string()] } else { values };
        Some(format!("{name}({})", values.join(", ")))
    }

    /// A zero of a type in the subset: the value a function returns when its tail has none. `None` for a type that
    /// cannot run on the GPU (its refusal is recorded where the type is used).
    fn zero_value(&mut self, ty: &Ty) -> Option<String> {
        match ty {
            Ty::Int => Some("0i".into()),
            Ty::Bool => Some("false".into()),
            Ty::Color => Some("vec4f(0.0f, 0.0f, 0.0f, 0.0f)".into()),
            Ty::Record(fields, _) => {
                let mut parts = Vec::new();
                for (_, t) in fields {
                    if !no_value(t) {
                        parts.push(self.zero_value(t)?);
                    }
                }
                self.ctor(ty, parts)
            }
            Ty::Tuple(items) => {
                let mut parts = Vec::new();
                for t in items {
                    if !no_value(t) {
                        parts.push(self.zero_value(t)?);
                    }
                }
                self.ctor(ty, parts)
            }
            other => Some(zero(other)),
        }
    }

    /// Emits the function of an instance, the functions it calls first. Returns its WGSL name, or `None` when it
    /// cannot be a shader (the refusal is recorded). `at` is the span of the call, for recursion.
    fn instance(&mut self, i: usize, at: Option<&Span>) -> Option<String> {
        if let Some(name) = self.names.get(&i) {
            return Some(name.clone());
        }
        let inst = &self.mono.instances[i];
        let func = &inst.func;
        let name = format!(
            "kl_{i}_{}",
            func.name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect::<String>()
        );
        if let Some(start) = self.visiting.iter().position(|&v| v == i) {
            // The cycle `f -> g -> f`: the functions from the first call of `f` on the stack, then `f` again.
            let mut chain: Vec<String> =
                self.visiting[start..].iter().map(|&v| self.mono.instances[v].func.name.clone()).collect();
            chain.push(func.name.clone());
            let span = at.cloned().unwrap_or_else(|| self.cur.span.clone());
            let message = format!("the recursion `{}` cannot run on the GPU", chain.join(" -> "));
            return self.refuse(&span, message).map(|_| name);
        }
        let Ty::Fn(params, ret) = &func.ty else {
            return None;
        };
        self.visiting.push(i);
        // A function of the packages is refused at its call: the place is the caller's expression.
        let external = of_package(&func.file) && at.is_some();
        let (file, place) = match at {
            Some(call) if external => (self.cur.file.clone(), call.clone()),
            _ => (func.file.clone(), func.body.span.clone()),
        };
        let mut next = Func::new(file, place);
        next.external = external;
        let saved = std::mem::replace(&mut self.cur, next);
        let saved_vars = std::mem::replace(&mut self.vars, assigned_slots(&func.body));
        let mut sig = Vec::new();
        for (k, p) in params.iter().enumerate().take(func.params) {
            if no_value(p) {
                // `content` is the only function value on the GPU: the parameter is the name it has in the body.
                continue;
            }
            match self.wgsl_ty(p) {
                Some(t) => sig.push(format!("v{k}: {t}")),
                None => {
                    let span = self.cur.span.clone();
                    self.refuse(&span, format!("a parameter of type {p} cannot run on the GPU"));
                }
            }
        }
        let ret_text = match &**ret {
            Ty::Unit => String::new(),
            other => match self.wgsl_ty(other) {
                Some(t) => format!(" -> {t}"),
                None => {
                    let span = self.cur.span.clone();
                    self.refuse(&span, format!("a result of type {other} cannot run on the GPU"));
                    String::new()
                }
            },
        };
        let value = self.expr(&func.body);
        if !matches!(**ret, Ty::Unit) {
            match value {
                Some(v) => self.push(format!("return {v};")),
                // The tail has no value: it always leaves (a loop without a `break`, a `return` in each branch). naga
                // still wants a value, which is never read.
                None => {
                    if let Some(zero) = self.zero_value(ret) {
                        self.push(format!("return {zero};"));
                    }
                }
            }
        }
        let lines = std::mem::replace(&mut self.cur, saved).lines;
        self.vars = saved_vars;
        let body: Vec<String> = lines.iter().map(|l| format!("    {l}")).collect();
        let text = format!("fn {name}({}){ret_text} {{\n{}\n}}\n", sig.join(", "), body.join("\n"));
        self.visiting.pop();
        self.names.insert(i, name.clone());
        self.functions.push(text);
        Some(name)
    }

    /// The input and the parameters of a root (the types of its first and second parameter).
    fn entry_types(&self, root: usize) -> (Ty, Option<Ty>) {
        let Ty::Fn(params, _) = &self.mono.instances[root].func.ty else {
            return (Ty::Unit, None);
        };
        (params.first().cloned().unwrap_or(Ty::Unit), params.get(1).cloned())
    }

    /// The entry `paint(in: Input, p: Params)`: it builds the function's records from the input and the parameters,
    /// and calls the root. A field of the input the function does not read is not passed (`0.0`, as the input is
    /// zero): only the fields of the input record are read, so `time` and `pointer` are read only when used.
    fn entry(&mut self, entry_name: &str, root: &str, input: &Ty, params: Option<&Ty>) -> String {
        let input_ty = match self.wgsl_ty(input) {
            Some(_) => input.clone(),
            None => Ty::Record(Vec::new(), None),
        };
        let mut args = Vec::new();
        let mut value_of = Vec::new();
        if let Ty::Record(fields, _) = &input_ty {
            for (label, t) in fields {
                if no_value(t) {
                    continue;
                }
                value_of.push(if self.reads.contains(label) { format!("in.{label}") } else { zero(t) });
            }
        }
        if let Some(ctor) = self.ctor(&input_ty, value_of) {
            args.push(ctor);
        }
        let mut sig = "in: Input".to_string();
        let mut struct_text = String::new();
        if let Some(p_ty) = params {
            let mut members = Vec::new();
            let mut values = Vec::new();
            if let Ty::Record(fields, _) = p_ty {
                for (label, t) in fields {
                    // A `bool` is a `u32` in the uniform block (the parameter of a file takes it so too). A member is
                    // `f_LABEL` as the fields are: `kachel-shader` gives the parameter its Kachel name back.
                    let wty = match t {
                        Ty::Bool => "u32".to_string(),
                        _ => self.wgsl_ty(t).unwrap_or_else(|| "f32".into()),
                    };
                    members.push(format!("    {}: {wty},", field_name(label)));
                    let source = format!("p.{}", field_name(label));
                    values.push(if matches!(t, Ty::Bool) { format!("({source} != 0u)") } else { source });
                }
            }
            if members.is_empty() {
                members.push("    f_unused: f32,".into());
            }
            struct_text = format!("struct Params {{\n{}\n}}\n", members.join("\n"));
            if let Some(ctor) = self.ctor(p_ty, values) {
                args.push(ctor);
            }
            sig.push_str(", p: Params");
        }
        format!("{struct_text}\nfn {entry_name}({sig}) -> vec4f {{\n    return {root}({});\n}}\n", args.join(", "))
    }

    /// The value of an expression, as a name or a literal; `None` for a value of unit type, or a refusal.
    fn expr(&mut self, e: &Expr) -> Option<String> {
        match &e.kind {
            ExprKind::Int(v) => match i32::try_from(*v) {
                Ok(v) => Some(int_text(v)),
                Err(_) => self.refuse(&e.span, "an int literal outside 32 bits cannot run on the GPU".into()),
            },
            ExprKind::Float(v) | ExprKind::Length(v) => match float_text(*v) {
                Some(text) => Some(text),
                None => self.refuse(&e.span, "a float literal outside 32 bits cannot run on the GPU".into()),
            },
            ExprKind::Bool(b) => Some(b.to_string()),
            ExprKind::Color(c) => Some(premultiplied(*c)),
            ExprKind::Unit => None,
            // The value now: a later operand may assign the slot (`x + (if c then x = 5.0 x else 0.0 end)`).
            ExprKind::Local(_) | ExprKind::Field { .. } | ExprKind::TupleItem { .. } if no_value(&e.ty) => {
                if let ExprKind::Field { base, label } = &e.kind {
                    if self.input.as_ref() == Some(&base.ty) {
                        self.reads.insert(label.to_string());
                    } else {
                        // Another record holds the function: its base is evaluated, so what is wrong in it is refused.
                        self.expr(base)?;
                    }
                }
                if let ExprKind::TupleItem { base, .. } = &e.kind {
                    self.expr(base)?;
                }
                Some("content".into())
            }
            ExprKind::Local(slot) if self.vars.contains(slot) => Some(self.bind(format!("v{slot}"))),
            ExprKind::Local(slot) => Some(format!("v{slot}")),
            ExprKind::Instance(_) => self.refuse(&e.span, "a function value cannot run on the GPU".into()),
            ExprKind::Vector { args } => {
                let Ty::Vec(n) = *e.ty else {
                    return self.refuse(&e.span, "this vector cannot run on the GPU".into());
                };
                let parts = self.values(args)?;
                Some(self.bind(format!("vec{n}f({})", parts.join(", "))))
            }
            ExprKind::Field { base, label } => {
                if self.input.as_ref() == Some(&base.ty) {
                    self.reads.insert(label.to_string());
                }
                let b = self.expr(base)?;
                let member = if matches!(*base.ty, Ty::Record(..)) { field_name(label) } else { label.to_string() };
                Some(self.bind(format!("{b}.{member}")))
            }
            // A record of function values only is no value on the GPU: its members are evaluated, for their refusals.
            ExprKind::Record(fields) if no_value(&e.ty) => {
                for (_, v) in fields {
                    self.expr(v)?;
                }
                Some("content".into())
            }
            ExprKind::Record(fields) => {
                let mut parts = Vec::new();
                for (_, v) in fields {
                    let value = self.expr(v)?;
                    if !no_value(&v.ty) {
                        parts.push(value);
                    }
                }
                let text = self.ctor(&e.ty, parts)?;
                Some(self.bind(text))
            }
            // The smallest `i32`: its literal without the minus has no place in 32 bits.
            ExprKind::Neg(x) if matches!(x.kind, ExprKind::Int(v) if v == -i64::from(i32::MIN)) => {
                Some(int_text(i32::MIN))
            }
            ExprKind::Neg(x) => {
                let v = self.expr(x)?;
                Some(self.bind(format!("-{v}")))
            }
            ExprKind::Not(x) => {
                let v = self.expr(x)?;
                Some(self.bind(format!("!{v}")))
            }
            ExprKind::Binary { op, lhs, rhs } => self.binary(e, *op, lhs, rhs),
            ExprKind::If { cond, then, els } => self.if_expr(e, cond, then, els),
            ExprKind::Block { stmts, tail } => {
                for s in stmts {
                    self.stmt(s)?;
                }
                match tail {
                    Some(t) => self.expr(t),
                    None => None,
                }
            }
            ExprKind::Call { callee, args, .. } => {
                if let ExprKind::Builtin(b) = callee.kind {
                    return self.builtin(e, b, args);
                }
                if matches!(*callee.ty, Ty::Fn(..)) && !matches!(callee.kind, ExprKind::Instance(_)) {
                    // The callee is evaluated: a `content` name is the picture, and a lambda or an `if` between
                    // function values is refused there (ADR 0083, point 2).
                    let callee_text = self.expr(callee)?;
                    let parts = self.values(args)?;
                    return Some(self.bind(format!("{callee_text}({})", parts.join(", "))));
                }
                let ExprKind::Instance(i) = callee.kind else {
                    return self.refuse(&e.span, "a call of this kind cannot run on the GPU".into());
                };
                let before = self.refusals.len();
                let name = self.instance(i, Some(&e.span))?;
                let func = &self.mono.instances[i].func;
                if self.refusals.len() > before && of_package(&func.file) {
                    // A standard function: one refusal with its name (`time.now`), not one for each thing in its body.
                    let name = func.name.rsplit('/').next().unwrap_or_default().to_string();
                    self.refusals.truncate(before);
                    return self.refuse(&e.span, format!("`{name}` cannot run on the GPU"));
                }
                let parts = self.values(args)?;
                let call = format!("{name}({})", parts.join(", "));
                if matches!(*e.ty, Ty::Unit) {
                    self.push(format!("{call};"));
                    return None;
                }
                Some(self.bind(call))
            }
            ExprKind::Native { native, args, .. } => self.native(e, native, args),
            ExprKind::Global(g) => self.global(e, *g),
            ExprKind::Tuple(items) if no_value(&e.ty) => {
                for v in items {
                    self.expr(v)?;
                }
                Some("content".into())
            }
            ExprKind::Tuple(items) => {
                let parts = self.values(items)?;
                let text = self.ctor(&e.ty, parts)?;
                Some(self.bind(text))
            }
            ExprKind::TupleItem { base, index } => {
                let b = self.expr(base)?;
                Some(self.bind(format!("{b}.f{index}")))
            }
            ExprKind::Variant { enum_id, tag, args } if args.is_empty() && self.payload_free_index(*enum_id) => {
                Some(format!("{tag}i"))
            }
            ExprKind::Match { scrutinee, arms } => self.match_expr(e, scrutinee, arms),
            ExprKind::While { cond, body } => self.while_loop(e, cond, body),
            ExprKind::For { pat, iter, body } => self.for_loop(e, pat, iter, body),
            kind => {
                let what = not_in_subset(kind);
                self.refuse(&e.span, format!("{what} cannot run on the GPU"))
            }
        }
    }

    /// The values of several operands; `None` as soon as one is refused.
    fn values(&mut self, args: &[Expr]) -> Option<Vec<String>> {
        let mut out = Vec::new();
        for a in args {
            let value = self.expr(a)?;
            if !no_value(&a.ty) {
                out.push(value);
            }
        }
        Some(out)
    }

    fn stmt(&mut self, s: &Stmt) -> Option<()> {
        match s {
            Stmt::Let { slot, value } => {
                if no_value(&value.ty) {
                    // The value is `content` itself: a name, with nothing to bind. A `var` cannot hold it (ADR 0083).
                    // The refusal does not end the block: later violations of the function are reported too.
                    if self.vars.contains(slot) {
                        self.refuse(&value.span, "a function value cannot be assigned on the GPU".into());
                    } else {
                        self.expr(value);
                    }
                    return Some(());
                }
                let v = self.expr(value);
                if let Some(v) = v {
                    // A slot that is assigned is a `var`; any other stays a `let`.
                    let t = match self.wgsl_ty(&value.ty) {
                        Some(t) => t,
                        None => return None,
                    };
                    let keyword = if self.vars.contains(slot) { "var" } else { "let" };
                    self.push(format!("{keyword} v{slot}: {t} = {v};"));
                }
                Some(())
            }
            Stmt::Assign { slot, value } => {
                if no_value(&value.ty) {
                    self.refuse(&value.span, "a function value cannot be assigned on the GPU".into());
                    return Some(());
                }
                let v = self.expr(value)?;
                self.push(format!("v{slot} = {v};"));
                Some(())
            }
            Stmt::Expr(x) => {
                self.expr(x);
                Some(())
            }
            Stmt::Return(x) => {
                let v = self.expr(x)?;
                self.push(format!("return {v};"));
                Some(())
            }
            Stmt::Break => {
                self.push("break;".into());
                Some(())
            }
            Stmt::Continue => {
                self.push("continue;".into());
                Some(())
            }
            Stmt::Update { slot, root, path, value, span } => {
                let mut target = format!("v{slot}");
                let mut ty = root.clone();
                for step in path {
                    match (step, &ty) {
                        (PathStep::Field(label), Ty::Record(fields, _)) => {
                            target.push('.');
                            target.push_str(&field_name(label));
                            ty = fields.iter().find(|(l, _)| l.as_str() == &**label)?.1.clone();
                        }
                        (PathStep::Field(label), Ty::Vec(_) | Ty::Color) => {
                            target.push('.');
                            target.push_str(label);
                            ty = Ty::Float;
                        }
                        _ => {
                            self.refuse(span, "this assignment into a part of a value cannot run on the GPU".into());
                            return None;
                        }
                    }
                }
                let v = self.expr(value)?;
                self.push(format!("{target} = {v};"));
                Some(())
            }
            Stmt::WriteState { span, .. } => {
                self.refuse(span, "an assignment into a state cannot run on the GPU".into());
                None
            }
        }
    }

    /// Emits an expression into its own lines: the statements it needs, and its value.
    fn nested(&mut self, e: &Expr) -> (Vec<String>, Option<String>) {
        let saved = std::mem::take(&mut self.cur.lines);
        let v = self.expr(e);
        let lines = std::mem::replace(&mut self.cur.lines, saved);
        (lines, v)
    }

    fn push_nested(&mut self, lines: Vec<String>) {
        for l in lines {
            self.push(format!("    {l}"));
        }
    }

    fn if_expr(&mut self, e: &Expr, cond: &Expr, then: &Expr, els: &Expr) -> Option<String> {
        let c = self.expr(cond)?;
        let unit = matches!(*e.ty, Ty::Unit);
        let result = if unit { None } else { Some(self.temp()) };
        if let Some(t) = &result {
            let Some(wty) = self.wgsl_ty(&e.ty) else {
                return self.refuse(&e.span, format!("a value of type {} cannot run on the GPU", e.ty));
            };
            self.push(format!("var {t}: {wty};"));
        }
        self.push(format!("if ({c}) {{"));
        let (lines, v) = self.nested(then);
        self.push_nested(lines);
        if let (Some(t), Some(v)) = (&result, v) {
            self.push(format!("    {t} = {v};"));
        }
        self.push("} else {".into());
        let (lines, v) = self.nested(els);
        self.push_nested(lines);
        if let (Some(t), Some(v)) = (&result, v) {
            self.push(format!("    {t} = {v};"));
        }
        self.push("}".into());
        result
    }

    /// Whether the enum at this index of `Program::enums` (a variant's `enum_id`) has no payload.
    fn payload_free_index(&self, index: usize) -> bool {
        self.enums.get(index).is_some_and(|d| d.variants.iter().all(|(_, p)| p.is_empty()))
    }

    /// `match`: the arms are tried in order, with a flag that says one has matched. Each arm tests its pattern on the
    /// scrutinee (bound to a name first), binds its variables, runs its guard, then its body. No `switch`: its `break`
    /// would mean something else (ADR 0083, point 3).
    fn match_expr(&mut self, e: &Expr, scrutinee: &Expr, arms: &[crate::Arm]) -> Option<String> {
        let s = self.expr(scrutinee)?;
        let s = self.bind(s);
        let unit = matches!(*e.ty, Ty::Unit);
        let result = if unit { None } else { Some(self.temp()) };
        if let Some(t) = &result {
            let Some(wty) = self.wgsl_ty(&e.ty) else {
                return self.refuse(&e.span, format!("a value of type {} cannot run on the GPU", e.ty));
            };
            self.push(format!("var {t}: {wty};"));
        }
        let done = self.temp();
        self.push(format!("var {done}: bool = false;"));
        for arm in arms {
            let mut conds = Vec::new();
            let mut binds = Vec::new();
            self.pattern(&arm.pat, &s, &scrutinee.ty, &mut conds, &mut binds)?;
            let test = if conds.is_empty() { "true".to_string() } else { conds.join(" && ") };
            self.push(format!("if (!{done} && ({test})) {{"));
            for b in binds {
                self.push(format!("    {b}"));
            }
            let guard = match &arm.guard {
                Some(g) => {
                    let (lines, v) = self.nested(g);
                    self.push_nested(lines);
                    Some(v?)
                }
                None => None,
            };
            if let Some(g) = &guard {
                self.push(format!("    if ({g}) {{"));
            }
            self.push(format!("        {done} = true;"));
            let (lines, v) = self.nested(&arm.body);
            self.push_nested(lines);
            if let (Some(t), Some(v)) = (&result, v) {
                self.push(format!("        {t} = {v};"));
            }
            if guard.is_some() {
                self.push("    }".into());
            }
            self.push("}".into());
        }
        result
    }

    /// The tests and the bindings of a pattern against a value (a name, or a member of one). A literal or a variant
    /// without payload is a test; a variable is a binding. `None` (refused) for what the subset lacks.
    fn pattern(
        &mut self,
        pat: &MatchPat,
        value: &str,
        ty: &Ty,
        conds: &mut Vec<String>,
        binds: &mut Vec<String>,
    ) -> Option<()> {
        match pat {
            MatchPat::Wild => Some(()),
            MatchPat::Bind(slot) => {
                if no_value(ty) {
                    // A function value is `content`: the name is read as `content` where it is used, nothing is bound.
                    return Some(());
                }
                let wty = self.wgsl_ty(ty)?;
                let keyword = if self.vars.contains(slot) { "var" } else { "let" };
                binds.push(format!("{keyword} v{slot}: {wty} = {value};"));
                Some(())
            }
            MatchPat::Lit(Literal::Int(v)) => {
                let Ok(v) = i32::try_from(*v) else {
                    self.refuse(&self.cur.span.clone(), "an int literal outside 32 bits cannot run on the GPU".into());
                    return None;
                };
                conds.push(format!("{value} == {}", int_text(v)));
                Some(())
            }
            MatchPat::Lit(Literal::Bool(b)) => {
                conds.push(format!("{value} == {b}"));
                Some(())
            }
            MatchPat::Lit(Literal::Str(_)) => {
                self.refuse(&self.cur.span.clone(), "a string pattern cannot run on the GPU".into());
                None
            }
            MatchPat::Variant { enum_id, tag, args } if args.is_empty() && self.payload_free_index(*enum_id) => {
                conds.push(format!("{value} == {tag}i"));
                Some(())
            }
            MatchPat::Variant { .. } => {
                self.refuse(&self.cur.span.clone(), "an enum value with payload cannot run on the GPU".into());
                None
            }
            MatchPat::Tuple(pats) => {
                let Ty::Tuple(items) = ty else {
                    return None;
                };
                for (i, (p, t)) in pats.iter().zip(items).enumerate() {
                    self.pattern(p, &format!("{value}.f{i}"), t, conds, binds)?;
                }
                Some(())
            }
            MatchPat::Record(pairs) => {
                let Ty::Record(fields, _) = ty else {
                    return None;
                };
                // A pattern that names a field of the input reads it, as a field access does (ADR 0083, #193).
                if self.input.as_ref() == Some(ty) {
                    self.reads.extend(pairs.iter().map(|(label, _)| label.to_string()));
                }
                for (label, p) in pairs {
                    let t = fields.iter().find(|(l, _)| l.as_str() == &**label)?.1.clone();
                    self.pattern(p, &format!("{value}.{}", field_name(label)), &t, conds, binds)?;
                }
                Some(())
            }
        }
    }

    /// `while c do body end` is a `loop`: the statements of the condition run at each turn, then `break` unless it
    /// holds. The loop has no value (ADR 0083, point 3).
    fn while_loop(&mut self, e: &Expr, cond: &Expr, body: &Expr) -> Option<String> {
        if matches!(cond.kind, ExprKind::Bool(true)) && !leaves(body, true) {
            return self.refuse(&e.span, "a loop without an end cannot run on the GPU".into());
        }
        self.push("loop {".into());
        let (lines, c) = self.nested(cond);
        self.push_nested(lines);
        let c = c?;
        self.push(format!("    if (!({c})) {{ break; }}"));
        let (lines, _) = self.nested(body);
        self.push_nested(lines);
        self.push("}".into());
        None
    }

    /// `for i in range(a, b) do body end`: a `loop` whose counter is a hidden `var`, checked before the body and
    /// stepped in `continuing`, so that `continue` steps too. The bounds are evaluated once, in order. A range that is
    /// not the head of a loop is refused where it is used (`builtin`). The counter never passes `b`, so it cannot
    /// overflow.
    fn for_loop(&mut self, e: &Expr, pat: &MatchPat, iter: &Expr, body: &Expr) -> Option<String> {
        let ExprKind::Call { callee, args, .. } = &iter.kind else {
            return self.refuse(&iter.span, "this loop cannot run on the GPU: only `range(a, b)`".into());
        };
        if !matches!(callee.kind, ExprKind::Builtin(Builtin::Range)) {
            return self.refuse(&iter.span, "this loop cannot run on the GPU: only `range(a, b)`".into());
        }
        let slot = match pat {
            MatchPat::Bind(slot) => Some(*slot),
            MatchPat::Wild => None,
            _ => return self.refuse(&e.span, "this pattern of `for` cannot run on the GPU".into()),
        };
        let lo = self.expr(&args[0])?;
        let lo = self.bind(lo);
        let hi = self.expr(&args[1])?;
        let hi = self.bind(hi);
        let n = self.temp();
        self.push(format!("var {n}: i32 = {lo};"));
        self.push("loop {".into());
        self.push(format!("    if (!({n} < {hi})) {{ break; }}"));
        if let Some(slot) = slot {
            let keyword = if self.vars.contains(&slot) { "var" } else { "let" };
            self.push(format!("    {keyword} v{slot}: i32 = {n};"));
        }
        let (lines, _) = self.nested(body);
        self.push_nested(lines);
        self.push("    continuing {".into());
        self.push(format!("        {n} = {n} + 1i;"));
        self.push("    }".into());
        self.push("}".into());
        None
    }

    fn binary(&mut self, e: &Expr, op: BinOp, lhs: &Expr, rhs: &Expr) -> Option<String> {
        if matches!(op, BinOp::And | BinOp::Or) {
            let l = self.expr(lhs)?;
            let (lines, r) = self.nested(rhs);
            let r = r?;
            if lines.is_empty() {
                let sym = if op == BinOp::And { "&&" } else { "||" };
                return Some(self.bind(format!("{l} {sym} {r}")));
            }
            // The right side has statements: it runs only when it is needed.
            let t = self.temp();
            self.push(format!("var {t}: bool = {l};"));
            let test = if op == BinOp::And { t.clone() } else { format!("!{t}") };
            self.push(format!("if ({test}) {{"));
            self.push_nested(lines);
            self.push(format!("    {t} = {r};"));
            self.push("}".into());
            return Some(t);
        }
        let sym = match op {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Rem => "%",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            _ => return self.refuse(&e.span, "this operator cannot run on the GPU".into()),
        };
        let mut l = self.expr(lhs)?;
        let mut r = self.expr(rhs)?;
        // naga refuses an int `/` and `%` by a zero it can see, also through a `let`; from a `var` it is a value of the
        // run, where `x / 0` is `x` and `x % 0` is `0` (#198). A literal other than 0 needs none.
        let int_division = matches!(op, BinOp::Div | BinOp::Rem) && matches!(*rhs.ty, Ty::Int);
        if int_division && !matches!(rhs.kind, ExprKind::Int(v) if v != 0) {
            let t = self.temp();
            self.push(format!("var {t} = {r};"));
            r = t;
        }
        // Two literals would be folded by naga, which refuses `1.0 / 0.0` as a constant: the left one is bound to a
        // `var` first (ADR 0083, point 2 of the compiler).
        if is_literal(lhs) && is_literal(rhs) {
            let t = self.temp();
            self.push(format!("var {t} = {l};"));
            l = t;
        }
        // Equal vectors, colours, tuples and records compare as a whole (ADR 0084, ADR 0083 point 4): the components.
        let text = match op {
            BinOp::Eq | BinOp::Ne => {
                if self.input.as_ref() == Some(&lhs.ty) {
                    // A comparison of the whole input reads each of its fields.
                    if let Ty::Record(fields, _) = &*lhs.ty {
                        self.reads.extend(fields.iter().map(|(label, _)| label.clone()));
                    }
                }
                let composite = matches!(*lhs.ty, Ty::Vec(_) | Ty::Color | Ty::Tuple(_) | Ty::Record(..));
                match (composite, op) {
                    (false, _) => format!("{l} {sym} {r}"),
                    (true, BinOp::Eq) => self.equal(&lhs.ty, &l, &r),
                    (true, _) => format!("!({})", self.equal(&lhs.ty, &l, &r)),
                }
            }
            _ => format!("{l} {sym} {r}"),
        };
        Some(self.bind(text))
    }

    /// The test that two values of a type are equal: the components of vectors, tuples and records, and the tags of
    /// enums (WGSL has no `==` on structs, and `all` of a vector is not one value).
    fn equal(&self, ty: &Ty, l: &str, r: &str) -> String {
        match ty {
            Ty::Vec(_) | Ty::Color => format!("all({l} == {r})"),
            Ty::Tuple(items) => {
                let parts: Vec<String> = items
                    .iter()
                    .enumerate()
                    .map(|(i, t)| self.equal(t, &format!("{l}.f{i}"), &format!("{r}.f{i}")))
                    .collect();
                if parts.is_empty() {
                    "true".into()
                } else {
                    parts.join(" && ")
                }
            }
            Ty::Record(fields, _) => {
                let parts: Vec<String> = fields
                    .iter()
                    .map(|(label, t)| {
                        let m = field_name(label);
                        self.equal(t, &format!("{l}.{m}"), &format!("{r}.{m}"))
                    })
                    .collect();
                if parts.is_empty() {
                    "true".into()
                } else {
                    parts.join(" && ")
                }
            }
            _ => format!("{l} == {r}"),
        }
    }

    /// A value that naga must not fold: a literal operand is bound to a `var` first (as for `1.0 / 0.0`).
    fn opaque(&mut self, e: &Expr, value: String) -> String {
        if !is_literal(e) {
            return value;
        }
        let t = self.temp();
        self.push(format!("var {t} = {value};"));
        t
    }

    /// A top-level `let` that a shader reads: its initializer is a function without parameters, called at the read. A `let`
    /// that has no initializer (a source) is refused.
    fn global(&mut self, e: &Expr, global: usize) -> Option<String> {
        if matches!(*e.ty, Ty::Signal) {
            return self
                .refuse(&e.span, "package state cannot run on the GPU: hand its value over as a parameter".into());
        }
        let Some(&(_, init)) = self.mono.inits.iter().find(|(g, _)| *g == global) else {
            return self.refuse(&e.span, "a source cannot run on the GPU".into());
        };
        let name = self.instance(init, Some(&e.span))?;
        Some(self.bind(format!("{name}()")))
    }

    /// The built-in functions of the subset: `float`, `int`, `px`, `min` and `max` of numbers. Their
    /// meaning on the GPU: `int` of a float saturates (WGSL), where the CPU panics outside i64 or on NaN (E0507).
    fn builtin(&mut self, e: &Expr, b: Builtin, args: &[Expr]) -> Option<String> {
        match (b, args) {
            (Builtin::Range, _) => self.refuse(&e.span, "a range as a value cannot run on the GPU".into()),
            (Builtin::Float, [x]) if matches!(*x.ty, Ty::Int) => {
                let v = self.expr(x)?;
                Some(self.bind(format!("f32({v})")))
            }
            (Builtin::Float, [x]) if matches!(*x.ty, Ty::Float | Ty::Length) => self.expr(x),
            (Builtin::Px, [x]) => self.expr(x),
            (Builtin::Int, [x]) => {
                let v = self.expr(x)?;
                let v = self.opaque(x, v);
                Some(self.bind(format!("i32({v})")))
            }
            (Builtin::Min | Builtin::Max, [a, c]) if matches!(*a.ty, Ty::Float | Ty::Length | Ty::Int) => {
                let l = self.expr(a)?;
                let r = self.expr(c)?;
                let l = self.opaque(a, l);
                let r = self.opaque(c, r);
                let f = if b == Builtin::Min { "min" } else { "max" };
                Some(self.bind(format!("{f}({l}, {r})")))
            }
            _ => self.refuse(&e.span, format!("`{}` cannot run on the GPU", b.name())),
        }
    }

    /// The natives of the subset: the float functions of `std/math` (the Kachel functions around them are instances).
    fn native(&mut self, e: &Expr, native: &Native, args: &[Expr]) -> Option<String> {
        let op = match native {
            Native::Float(op) => *op,
            Native::Math(math) => return self.math(e, *math, args),
            _ => return self.refuse(&e.span, "this standard function cannot run on the GPU yet".into()),
        };
        let parts = self.values(args)?;
        let text = match (op, parts.as_slice()) {
            (FloatOp::Log10, [x]) => format!("log({x}) / log(10.0f)"),
            (FloatOp::Ln, [x]) => format!("log({x})"),
            (FloatOp::Round, [x]) => {
                self.round = true;
                format!("kl_round({x})")
            }
            (FloatOp::Pow, [x, y]) => {
                self.pow = true;
                format!("kl_pow({x}, {y})")
            }
            (FloatOp::Atan2, [y, x]) => format!("atan2({y}, {x})"),
            (FloatOp::Sqrt, [x]) => format!("sqrt({x})"),
            (FloatOp::Floor, [x]) => format!("floor({x})"),
            (FloatOp::Ceil, [x]) => format!("ceil({x})"),
            (FloatOp::Trunc, [x]) => format!("trunc({x})"),
            (FloatOp::Abs, [x]) => format!("abs({x})"),
            (FloatOp::Sin, [x]) => format!("sin({x})"),
            (FloatOp::Cos, [x]) => format!("cos({x})"),
            (FloatOp::Tan, [x]) => format!("tan({x})"),
            (FloatOp::Exp, [x]) => format!("exp({x})"),
            _ => return self.refuse(&e.span, "this standard function cannot run on the GPU yet".into()),
        };
        Some(self.bind(text))
    }

    /// The other natives of `std/math` in the subset: `is_nan` and `is_finite` (tests of the bits: a driver may take a float
    /// for a number, and then `x != x` is always false), the wrapping integer arithmetic (WGSL
    /// wraps an `i32` as well) and `noise` (`NOISE`).
    fn math(&mut self, e: &Expr, math: MathOp, args: &[Expr]) -> Option<String> {
        let text = match (math, args) {
            (MathOp::IsNan, [x]) => {
                let v = self.expr(x)?;
                let v = self.opaque(x, v);
                format!("(bitcast<u32>({v}) & 2147483647u) > 2139095040u")
            }
            (MathOp::IsFinite, [x]) => {
                let v = self.expr(x)?;
                let v = self.opaque(x, v);
                format!("(bitcast<u32>({v}) & 2139095040u) != 2139095040u")
            }
            (MathOp::Noise, [x]) => {
                self.noise = true;
                let v = self.expr(x)?;
                format!("kl_noise({v})")
            }
            (MathOp::WrappingAdd | MathOp::WrappingSub | MathOp::WrappingMul, [a, c]) => {
                let l = self.expr(a)?;
                let r = self.expr(c)?;
                let l = self.opaque(a, l);
                let r = self.opaque(c, r);
                let sym = match math {
                    MathOp::WrappingAdd => "+",
                    MathOp::WrappingSub => "-",
                    _ => "*",
                };
                format!("{l} {sym} {r}")
            }
            _ => return self.refuse(&e.span, "this standard function cannot run on the GPU yet".into()),
        };
        Some(self.bind(text))
    }
}

/// Checks the WGSL of a shader function with naga, as a file is checked (ADR 0083, point 4). What naga refuses is a defect
/// of the compiler, not of the program: E0026, with the function's body as the place.
pub fn check(text: &str, shader: &ShaderFunction, program: &Program) -> Result<kachel_shader::Compiled, Refusal> {
    let function = &program.functions[shader.function];
    match kachel_shader::compile_generated(text, shader.use_) {
        Ok(compiled) => Ok(compiled),
        Err(error) => Err(finish(
            shader,
            vec![Refusal {
                code: "E0026",
                file: function.file.clone(),
                span: function.body.span.clone(),
                message: format!(
                    "internal error: the WGSL made from `{}` is refused: {}; report it with `kachel dump --stage=wgsl`",
                    function.name, error.message
                ),
                site: None,
            }],
        )
        .remove(0)),
    }
}

/// The shared step of the commands (ADR 0083, M8-07): every shader function of the analysed program is generated and
/// checked, and one that passes is added to `analysis.shaders` under its name and use, where a paint finds it. The
/// refusals are returned (E0346 for the subset, E0026 for WGSL that naga refuses). A program without shader functions
/// is not lowered here.
pub fn attach_shader_functions(analysis: &mut kachel_sema::Analysis) -> Vec<Refusal> {
    attach(analysis, &mut CheckedShaders::default()).0
}

/// `attach_shader_functions` for a caller that may run the program: the refusals, and the program of a run (`lower_for_run`)
/// if the shaders needed it, so that it is not lowered again (#337).
pub fn attach_and_lower(analysis: &mut kachel_sema::Analysis) -> (Vec<Refusal>, Option<Program>) {
    attach(analysis, &mut CheckedShaders::default())
}

/// `attach_shader_functions` and `lower` in one, for a caller that needs both on one thread (a reload): the program is
/// lowered once (#198), as a run needs it (`lower_for_run`). The program has errors if there are refusals, and is not to be run.
/// A shader whose WGSL `kept` holds is not checked again (ADR 0097).
pub fn lower_with_shaders(
    analysis: &mut kachel_sema::Analysis,
    kept: &mut CheckedShaders,
) -> Result<Program, Vec<Refusal>> {
    let (refusals, lowered) = attach(analysis, kept);
    if !refusals.is_empty() {
        return Err(refusals);
    }
    Ok(lowered.unwrap_or_else(|| crate::lower_for_run(analysis)))
}

/// The shader functions that passed in the last round, by their WGSL and use (ADR 0097).
#[derive(Default)]
pub struct CheckedShaders {
    kept: BTreeMap<(String, kachel_shader::Use), Arc<kachel_shader::Compiled>>,
}

/// The refusals, and the program if it was lowered for them, with the shaders made here.
fn attach(analysis: &mut kachel_sema::Analysis, kept: &mut CheckedShaders) -> (Vec<Refusal>, Option<Program>) {
    // A program that did not check is not lowered: its names may not resolve (the commands still report its errors).
    if analysis.diagnostics.iter().any(|d| d.severity == kachel_diag::Severity::Error) {
        return (Vec::new(), None);
    }
    let has_functions = analysis.packages.iter().any(|p| p.model.shader_calls.values().any(|c| c.function.is_some()));
    if !has_functions {
        return (Vec::new(), None);
    }
    let mut program = crate::lower_for_run(analysis);
    let mut refusals: Vec<Refusal> = Vec::new();
    let mut before = std::mem::take(&mut kept.kept);
    let dynamic = dynamic_functions(&program);
    for shader in &program.shader_functions {
        let found = match generate_with(&program, shader, dynamic.clone()) {
            Err(list) => list,
            Ok(text) => match before
                .remove(&(text.clone(), shader.use_))
                .map_or_else(|| check(&text, shader, &program).map(Arc::new), Ok)
            {
                Ok(compiled) => {
                    analysis.shaders.insert((shader.name.clone(), shader.use_), Arc::clone(&compiled));
                    kept.kept.insert((text, shader.use_), compiled);
                    continue;
                }
                Err(refused) => vec![refused],
            },
        };
        // One refusal per place, even when several shaders reach it: the first shader that reaches it names it.
        for r in found {
            let same_place =
                |o: &Refusal| o.code == r.code && o.file == r.file && o.span == r.span && o.message == r.message;
            if !refusals.iter().any(same_place) {
                refusals.push(r);
            }
        }
    }
    // The only part of the program that the shaders change (see `lower`).
    program.shaders = analysis.shaders.clone();
    (refusals, Some(program))
}

/// The shader functions of an analysed program, in a fixed order: by name (which numbers the functions), then
/// the function and its parameters. One function per name: its first call is its site.
pub fn shader_functions(calls: Vec<ShaderFunction>) -> Vec<ShaderFunction> {
    let mut calls = calls;
    calls.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then(a.function.cmp(&b.function))
            .then(format!("{:?}", a.params).cmp(&format!("{:?}", b.params)))
            .then(format!("{:?}", a.site).cmp(&format!("{:?}", b.site)))
    });
    calls.dedup_by(|a, b| a.name == b.name);
    calls
}

#[cfg(test)]
#[path = "wgsl_tests.rs"]
mod tests;
