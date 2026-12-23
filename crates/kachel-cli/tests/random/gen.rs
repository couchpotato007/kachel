//! The random program generator of ADR 0055: for a seed, a well-typed Kachel program. The programs are built as a small
//! syntax tree (`Module`), so that the reducer (`reduce.rs`) can remove parts of them, and rendered to source text.
//! Expressions are rendered with full parentheses, so the text never depends on operator precedence.

#![allow(dead_code)]

use std::collections::BTreeSet;

/// SplitMix64 (ADR 0055, point 1): the same seed gives the same numbers on every machine.
pub struct Rng {
    state: u64,
}

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number in `0..n` (`n > 0`).
    pub fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }

    /// True with the given percent chance.
    pub fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    /// One of `items`.
    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }

    /// Shuffles `items` in place (Fisher-Yates).
    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            let j = self.below(i as u64 + 1) as usize;
            items.swap(i, j);
        }
    }
}

/// The field names of the generated records.
const FIELDS: [&str; 5] = ["a", "b", "x", "y", "label"];

/// The types of the generated programs. A record type has scalar fields only.
#[derive(Clone, Debug, PartialEq)]
pub enum Ty {
    Int,
    Float,
    Str,
    Bool,
    Record(Vec<(String, Ty)>),
    /// An enum declared by the program, by name.
    Enum(String),
    /// `[T]`.
    Array(Box<Ty>),
    /// `Map[K, V]`; the key is `int` or `string`.
    Map(Box<Ty>, Box<Ty>),
    /// `Option[T]`.
    Option(Box<Ty>),
    /// `fn(A, B) -> R`.
    Fun(Vec<Ty>, Box<Ty>),
    /// `Vec2`, `Vec3` or `Vec4` (ADR 0084): the number of components.
    Vec(u8),
}

impl Ty {
    /// The type as written in Kachel.
    fn render(&self) -> String {
        match self {
            Ty::Int => "int".into(),
            Ty::Float => "float".into(),
            Ty::Str => "string".into(),
            Ty::Bool => "bool".into(),
            Ty::Record(fields) => {
                let fields: Vec<String> = fields.iter().map(|(name, ty)| format!("{name}: {}", ty.render())).collect();
                format!("{{{}}}", fields.join(", "))
            }
            Ty::Enum(name) => name.clone(),
            Ty::Array(elem) => format!("[{}]", elem.render()),
            Ty::Map(key, value) => format!("Map[{}, {}]", key.render(), value.render()),
            Ty::Option(inner) => format!("Option[{}]", inner.render()),
            Ty::Fun(params, ret) => {
                let params: Vec<String> = params.iter().map(Ty::render).collect();
                format!("fn({}) -> {}", params.join(", "), ret.render())
            }
            Ty::Vec(n) => format!("Vec{n}"),
        }
    }
}

/// An enum declared by the program: its variants with their payload types (scalars).
#[derive(Clone, Debug)]
pub struct EnumDef {
    pub name: String,
    pub variants: Vec<(String, Vec<Ty>)>,
}

/// A pattern of a `match` arm.
#[derive(Clone, Debug)]
pub enum Pat {
    Wild,
    /// A name, which binds the value.
    Bind(String),
    Int(u64),
    /// A variant with one sub-pattern per payload field (`Some`, `None` and the enums' variants).
    Variant(String, Vec<Pat>),
}

/// One arm of a `match`: `pattern if guard => body`.
#[derive(Clone, Debug)]
pub struct Arm {
    pub pat: Pat,
    pub guard: Option<Expr>,
    pub body: Expr,
}

/// A piece of a string literal.
#[derive(Clone, Debug)]
pub enum Part {
    /// Text as it is written between the quotes (escapes already applied).
    Text(String),
    /// `{expr}`.
    Interp(Expr),
}

/// An expression. Every node has a type that the generator chose by construction.
#[derive(Clone, Debug)]
pub enum Expr {
    Int(u64),
    /// `whole.hundredths`, always with two digits after the dot.
    Float(u64, u64),
    Str(Vec<Part>),
    Bool(bool),
    Var(String),
    /// `(a op b)` for arithmetic, comparisons, `and`, `or`, `..`.
    Bin(&'static str, Box<Expr>, Box<Expr>),
    /// `(-a)`.
    Neg(Box<Expr>),
    /// `(not a)`.
    Not(Box<Expr>),
    /// `float(a)`.
    FloatOf(Box<Expr>),
    /// `{a = 1, x = "s"}`: the fields in declaration order.
    Record(Vec<(String, Expr)>),
    /// `(a).name`: a field of a record, or a component or a swizzle of a vector.
    Field(Box<Expr>, String),
    /// `vecN(a, b, ...)`: the components of the `float` arguments in order (ADR 0084).
    Maker(u8, Vec<Expr>),
    /// `{a with name = value}`.
    With(Box<Expr>, String, Box<Expr>),
    /// A variant of an enum, with its payload (empty for a payload-less variant).
    Variant(String, Vec<Expr>),
    /// `match scrutinee` with its arms.
    Match(Box<Expr>, Vec<Arm>),
    /// `[a, b]`.
    Array(Vec<Expr>),
    /// `(a)[i]`.
    Index(Box<Expr>, Box<Expr>),
    /// A call of a built-in or of a `std/map` function: `name(args)`.
    Call(&'static str, Vec<Expr>),
    /// A call of a top-level function of the program.
    FnCall(String, Vec<Expr>),
    /// `Some(a)`.
    Some(Box<Expr>),
    /// `None`; only where its type is written down (a `let`, a `var`, a function's result).
    None,
    /// `(try a)`: inside a function that returns an `Option`.
    Try(Box<Expr>),
    /// `fn(x: int): int body end`.
    Lambda(Vec<(String, Ty)>, Ty, Box<Expr>),
    /// `(f)(args)`.
    Apply(Box<Expr>, Vec<Expr>),
    /// `if c then a else b end`.
    If(Box<Expr>, Box<Expr>, Box<Expr>),
}

/// The pattern of a `for` loop.
#[derive(Clone, Debug)]
pub enum ForPat {
    Name(String),
    /// `(k, v)` over the entries of a map.
    Pair(String, String),
}

/// A statement of a block.
#[derive(Clone, Debug)]
pub enum Stmt {
    Let(String, Ty, Expr),
    /// `var name: T = e`.
    Var(String, Ty, Expr),
    /// `name[index] = value` for a `var` array.
    AssignIndex(String, Expr, Expr),
    Print(Expr),
    /// `if cond then ... end`.
    If(Expr, Vec<Stmt>),
    /// `var counter: int = 0` and `while counter < bound do counter += 1 ... end`.
    While(String, u64, Vec<Stmt>),
    For(ForPat, Expr, Vec<Stmt>),
    Break,
    Continue,
}

/// A top-level function: its parameters, its result type, the statements of its body and its result expression.
#[derive(Clone, Debug)]
pub struct FnDef {
    pub name: String,
    pub params: Vec<(String, Ty)>,
    pub ret: Ty,
    pub body: Vec<Stmt>,
    pub tail: Expr,
}

/// A whole program: its imports, its enums, its functions and the body of `pub fn main()`.
#[derive(Clone, Debug, Default)]
pub struct Module {
    pub imports: Vec<&'static str>,
    pub enums: Vec<EnumDef>,
    pub fns: Vec<FnDef>,
    pub main: Vec<Stmt>,
}

/// A generated program: the syntax tree, its source text, and the constructs it uses (for the coverage tests).
pub struct Program {
    pub module: Module,
    pub source: String,
    pub constructs: BTreeSet<&'static str>,
}

/// Renders a module as Kachel source.
pub fn render(module: &Module) -> String {
    let mut out = String::new();
    for import in &module.imports {
        out.push_str(&format!("import \"{import}\"\n"));
    }
    if !module.imports.is_empty() {
        out.push('\n');
    }
    for def in &module.enums {
        out.push_str(&format!("enum {}\n", def.name));
        for (name, payload) in &def.variants {
            if payload.is_empty() {
                out.push_str(&format!("  {name}\n"));
            } else {
                let types: Vec<String> = payload.iter().map(Ty::render).collect();
                out.push_str(&format!("  {name}({})\n", types.join(", ")));
            }
        }
        out.push_str("end\n\n");
    }
    for f in &module.fns {
        let params: Vec<String> = f.params.iter().map(|(name, ty)| format!("{name}: {}", ty.render())).collect();
        out.push_str(&format!("fn {}({}): {}\n", f.name, params.join(", "), f.ret.render()));
        render_block(&f.body, 1, &mut out);
        out.push_str(&format!("  {}\nend\n\n", render_expr(&f.tail)));
    }
    out.push_str("pub fn main()\n");
    render_block(&module.main, 1, &mut out);
    out.push_str("end\n");
    out
}

/// Renders statements, indented by `indent` levels.
fn render_block(stmts: &[Stmt], indent: usize, out: &mut String) {
    let pad = "  ".repeat(indent);
    for stmt in stmts {
        match stmt {
            Stmt::Let(name, ty, value) => {
                out.push_str(&format!("{pad}let {name}: {} = {}\n", ty.render(), render_expr(value)));
            }
            Stmt::Var(name, ty, value) => {
                out.push_str(&format!("{pad}var {name}: {} = {}\n", ty.render(), render_expr(value)));
            }
            Stmt::AssignIndex(name, index, value) => {
                out.push_str(&format!("{pad}{name}[{}] = {}\n", render_expr(index), render_expr(value)));
            }
            Stmt::Print(value) => out.push_str(&format!("{pad}print({})\n", render_expr(value))),
            Stmt::If(cond, body) => {
                out.push_str(&format!("{pad}if {} then\n", render_expr(cond)));
                render_block(body, indent + 1, out);
                out.push_str(&format!("{pad}end\n"));
            }
            Stmt::While(counter, bound, body) => {
                out.push_str(&format!("{pad}var {counter}: int = 0\n"));
                out.push_str(&format!("{pad}while {counter} < {bound} do\n{pad}  {counter} += 1\n"));
                render_block(body, indent + 1, out);
                out.push_str(&format!("{pad}end\n"));
            }
            Stmt::For(pat, iter, body) => {
                let pat = match pat {
                    ForPat::Name(name) => name.clone(),
                    ForPat::Pair(k, v) => format!("({k}, {v})"),
                };
                out.push_str(&format!("{pad}for {pat} in {} do\n", render_expr(iter)));
                render_block(body, indent + 1, out);
                out.push_str(&format!("{pad}end\n"));
            }
            Stmt::Break => out.push_str(&format!("{pad}break\n")),
            Stmt::Continue => out.push_str(&format!("{pad}continue\n")),
        }
    }
}

fn render_expr(expr: &Expr) -> String {
    match expr {
        Expr::Int(n) => n.to_string(),
        Expr::Float(whole, hundredths) => format!("{whole}.{hundredths:02}"),
        Expr::Str(parts) => {
            let mut out = String::from("\"");
            for part in parts {
                match part {
                    Part::Text(text) => out.push_str(text),
                    Part::Interp(e) => out.push_str(&format!("{{{}}}", render_expr(e))),
                }
            }
            out.push('"');
            out
        }
        Expr::Bool(b) => b.to_string(),
        Expr::Var(name) => name.clone(),
        Expr::Bin(op, a, b) => format!("({} {op} {})", render_expr(a), render_expr(b)),
        Expr::Neg(a) => format!("(-{})", render_expr(a)),
        Expr::Maker(n, args) => {
            let args: Vec<String> = args.iter().map(render_expr).collect();
            format!("vec{n}({})", args.join(", "))
        }
        Expr::Not(a) => format!("(not {})", render_expr(a)),
        Expr::FloatOf(a) => format!("float({})", render_expr(a)),
        Expr::Record(fields) => {
            let fields: Vec<String> = fields.iter().map(|(name, e)| format!("{name} = {}", render_expr(e))).collect();
            format!("{{{}}}", fields.join(", "))
        }
        Expr::Field(a, name) => format!("({}).{name}", render_expr(a)),
        Expr::With(a, name, value) => format!("{{{} with {name} = {}}}", render_expr(a), render_expr(value)),
        Expr::Variant(name, args) if args.is_empty() => name.clone(),
        Expr::Variant(name, args) => {
            let args: Vec<String> = args.iter().map(render_expr).collect();
            format!("{name}({})", args.join(", "))
        }
        Expr::Array(items) => {
            let items: Vec<String> = items.iter().map(render_expr).collect();
            format!("[{}]", items.join(", "))
        }
        Expr::Index(a, i) => format!("({})[{}]", render_expr(a), render_expr(i)),
        Expr::Call(name, args) => {
            let args: Vec<String> = args.iter().map(render_expr).collect();
            format!("{name}({})", args.join(", "))
        }
        Expr::FnCall(name, args) => {
            let args: Vec<String> = args.iter().map(render_expr).collect();
            format!("{name}({})", args.join(", "))
        }
        Expr::Some(a) => format!("Some({})", render_expr(a)),
        Expr::None => "None".into(),
        Expr::Try(a) => format!("(try {})", render_expr(a)),
        Expr::Lambda(params, ret, body) => {
            let params: Vec<String> = params.iter().map(|(name, ty)| format!("{name}: {}", ty.render())).collect();
            format!("fn({}): {} {} end", params.join(", "), ret.render(), render_expr(body))
        }
        Expr::Apply(f, args) => {
            let args: Vec<String> = args.iter().map(render_expr).collect();
            format!("({})({})", render_expr(f), args.join(", "))
        }
        Expr::If(cond, a, b) => format!("if {} then {} else {} end", render_expr(cond), render_expr(a), render_expr(b)),
        Expr::Match(scrutinee, arms) => {
            let mut out = format!("match {}\n", render_expr(scrutinee));
            for arm in arms {
                let guard = arm.guard.as_ref().map(|g| format!(" if {}", render_expr(g))).unwrap_or_default();
                out.push_str(&format!("    {}{guard} => {}\n", render_pat(&arm.pat), render_expr(&arm.body)));
            }
            out.push_str("  end");
            out
        }
    }
}

fn render_pat(pat: &Pat) -> String {
    match pat {
        Pat::Wild => "_".into(),
        Pat::Bind(name) => name.clone(),
        Pat::Int(n) => n.to_string(),
        Pat::Variant(name, subs) if subs.is_empty() => name.clone(),
        Pat::Variant(name, subs) => {
            let subs: Vec<String> = subs.iter().map(render_pat).collect();
            format!("{name}({})", subs.join(", "))
        }
    }
}

/// A function the generator may call: its parameter and result types. `bounded`: the first parameter is a count,
/// which a call from outside gives as a literal below 40 (the recursion ends).
#[derive(Clone, Debug)]
struct Sig {
    name: String,
    params: Vec<Ty>,
    ret: Ty,
    bounded: bool,
}

/// The generator state: the random numbers, the variables in scope, and the constructs used so far.
struct Gen {
    rng: Rng,
    /// Variables in scope, with their types.
    scope: Vec<(String, Ty)>,
    constructs: BTreeSet<&'static str>,
    next_name: u32,
    /// The enums of the program.
    enums: Vec<EnumDef>,
    /// The modules the program imports, in order.
    imports: Vec<&'static str>,
    /// The `var`s of `main` (they may be assigned), with their types.
    mutable: Vec<(String, Ty)>,
    /// The functions generated so far: a function calls only these, so calls end (bounded recursion aside).
    fns: Vec<Sig>,
}

const TEXTS: [&str; 8] = ["a", "b c", "x", "\\n", "\\t", "\\\"", "\\\\", "\\u{2713}"];

impl Gen {
    fn fresh_name(&mut self) -> String {
        self.next_name += 1;
        format!("v{}", self.next_name)
    }

    fn fresh_fn(&mut self) -> String {
        self.next_name += 1;
        format!("f{}", self.next_name)
    }

    /// An expression of type `ty`; `depth` is the budget of nested operators.
    fn expr(&mut self, ty: &Ty, depth: u32) -> Expr {
        if depth == 0 || self.rng.chance(35) {
            return self.leaf(ty);
        }
        if let Ty::Record(fields) = ty {
            if self.rng.chance(40) {
                return self.with(ty, depth);
            }
            let fields = fields.clone();
            return self.record_literal(&fields, depth - 1);
        }
        if self.rng.chance(12) {
            return self.match_on(ty, depth);
        }
        if let Ty::Enum(name) = ty {
            let name = name.clone();
            return self.variant(&name, depth);
        }
        if let Ty::Fun(params, ret) = ty {
            let (params, ret) = (params.clone(), (**ret).clone());
            return self.lambda(params, ret, depth);
        }
        if let Ty::Vec(n) = ty {
            let n = *n;
            return self.vector(n, depth);
        }
        // A component of a vector, read as a `float` (ADR 0084).
        if *ty == Ty::Float && self.rng.chance(10) {
            self.constructs.insert("vec_component");
            let n = [2u8, 3, 4][self.rng.below(3) as usize];
            let base = self.expr(&Ty::Vec(n), depth - 1);
            let letter = "xyzw".chars().nth(self.rng.below(u64::from(n)) as usize).expect("a component");
            return Expr::Field(Box::new(base), letter.to_string());
        }
        if !matches!(ty, Ty::Array(_) | Ty::Map(_, _) | Ty::Option(_)) && self.rng.chance(20) {
            if let Some(e) = self.collection(ty, depth) {
                return e;
            }
        }
        if matches!(ty, Ty::Int | Ty::Float | Ty::Str | Ty::Bool) && self.rng.chance(15) {
            return self.field(ty, depth);
        }
        if self.rng.chance(12) {
            if let Some(e) = self.fn_call(ty, depth) {
                return e;
            }
        }
        match ty {
            Ty::Record(_) | Ty::Enum(_) | Ty::Fun(_, _) | Ty::Vec(_) => unreachable!("handled above"),
            Ty::Array(_) | Ty::Map(_, _) | Ty::Option(_) => {
                self.collection(ty, depth).expect("collections always have a form")
            }
            Ty::Int => match self.rng.below(3) {
                0 => {
                    self.constructs.insert("int_arith");
                    let op = *self.rng.pick(&["+", "-", "*"]);
                    Expr::Bin(op, Box::new(self.expr(ty, depth - 1)), Box::new(self.expr(ty, depth - 1)))
                }
                1 => {
                    self.constructs.insert("int_div");
                    let op = *self.rng.pick(&["/", "%"]);
                    // Mostly a nonzero literal divisor; sometimes any expression, which may panic (E0502).
                    let divisor =
                        if self.rng.chance(80) { Expr::Int(1 + self.rng.below(7)) } else { self.expr(ty, depth - 1) };
                    Expr::Bin(op, Box::new(self.expr(ty, depth - 1)), Box::new(divisor))
                }
                _ => {
                    self.constructs.insert("int_neg");
                    Expr::Neg(Box::new(self.expr(ty, depth - 1)))
                }
            },
            Ty::Float => match self.rng.below(3) {
                0 => {
                    self.constructs.insert("float_arith");
                    let op = *self.rng.pick(&["+", "-", "*", "/"]);
                    Expr::Bin(op, Box::new(self.expr(ty, depth - 1)), Box::new(self.expr(ty, depth - 1)))
                }
                1 => {
                    self.constructs.insert("float_of_int");
                    Expr::FloatOf(Box::new(self.expr(&Ty::Int, depth - 1)))
                }
                _ => {
                    self.constructs.insert("float_neg");
                    Expr::Neg(Box::new(self.expr(ty, depth - 1)))
                }
            },
            Ty::Str => {
                self.constructs.insert("string_concat");
                Expr::Bin("..", Box::new(self.expr(ty, depth - 1)), Box::new(self.expr(ty, depth - 1)))
            }
            Ty::Bool => match self.rng.below(4) {
                0 => {
                    self.constructs.insert("bool_logic");
                    let op = *self.rng.pick(&["and", "or"]);
                    Expr::Bin(op, Box::new(self.expr(ty, depth - 1)), Box::new(self.expr(ty, depth - 1)))
                }
                1 => {
                    self.constructs.insert("bool_not");
                    Expr::Not(Box::new(self.expr(ty, depth - 1)))
                }
                _ => {
                    self.constructs.insert("compare");
                    // Comparisons between two operands of one type: ints or floats.
                    let operand = self.rng.pick(&[Ty::Int, Ty::Float]).clone();
                    let op = *self.rng.pick(&["<", "<=", ">", ">=", "==", "!="]);
                    Expr::Bin(op, Box::new(self.expr(&operand, depth - 1)), Box::new(self.expr(&operand, depth - 1)))
                }
            },
        }
    }

    /// A vector of `n` components: an operator on two of its type, a vector beside a `float`, its negation, a swizzle
    /// of a `Vec4`, or a maker of `float`s (ADR 0084).
    fn vector(&mut self, n: u8, depth: u32) -> Expr {
        match self.rng.below(5) {
            0 => {
                self.constructs.insert("vec_arith");
                let op = *self.rng.pick(&["+", "-", "*", "/"]);
                Expr::Bin(op, Box::new(self.expr(&Ty::Vec(n), depth - 1)), Box::new(self.expr(&Ty::Vec(n), depth - 1)))
            }
            1 => {
                self.constructs.insert("vec_neg");
                Expr::Neg(Box::new(self.expr(&Ty::Vec(n), depth - 1)))
            }
            2 if n < 4 => {
                // A swizzle of two to three letters of a `Vec4`, in any order.
                self.constructs.insert("vec_swizzle");
                let letters: String =
                    (0..n).map(|_| "xyzw".chars().nth(self.rng.below(4) as usize).expect("a letter")).collect();
                Expr::Field(Box::new(self.expr(&Ty::Vec(4), depth - 1)), letters)
            }
            3 => {
                // A vector beside a `float`: `vector * float`, `float * vector` or `vector / float` (ADR 0084).
                self.constructs.insert("vec_mixed");
                let vector = self.expr(&Ty::Vec(n), depth - 1);
                let float = self.expr(&Ty::Float, depth - 1);
                match self.rng.below(3) {
                    0 => Expr::Bin("*", Box::new(vector), Box::new(float)),
                    1 => Expr::Bin("*", Box::new(float), Box::new(vector)),
                    _ => Expr::Bin("/", Box::new(vector), Box::new(float)),
                }
            }
            _ => self.maker(n, depth),
        }
    }

    /// `vecN(...)` of `float` components.
    fn maker(&mut self, n: u8, depth: u32) -> Expr {
        self.constructs.insert("vec_make");
        Expr::Maker(n, (0..n).map(|_| self.expr(&Ty::Float, depth.saturating_sub(1))).collect())
    }

    /// A literal or a variable of type `ty`.
    fn leaf(&mut self, ty: &Ty) -> Expr {
        let vars: Vec<String> = self.scope.iter().filter(|(_, t)| t == ty).map(|(n, _)| n.clone()).collect();
        if !vars.is_empty() && self.rng.chance(50) {
            self.constructs.insert("variable");
            return Expr::Var(self.rng.pick(&vars).clone());
        }
        match ty {
            Ty::Int => {
                self.constructs.insert("int");
                Expr::Int(if self.rng.chance(90) { self.rng.below(100) } else { self.rng.below(1_000_000) })
            }
            Ty::Float => {
                self.constructs.insert("float");
                Expr::Float(self.rng.below(1000), self.rng.below(100))
            }
            Ty::Vec(n) => {
                let n = *n;
                self.maker(n, 1)
            }
            Ty::Str => {
                self.constructs.insert("string");
                let mut parts = Vec::new();
                for _ in 0..self.rng.below(3) {
                    if self.rng.chance(40) {
                        self.constructs.insert("interpolation");
                        let inner = if self.rng.chance(50) { Ty::Int } else { Ty::Bool };
                        parts.push(Part::Interp(self.leaf(&inner)));
                    } else {
                        parts.push(Part::Text(self.rng.pick(&TEXTS).to_string()));
                    }
                }
                Expr::Str(parts)
            }
            Ty::Bool => {
                self.constructs.insert("bool");
                Expr::Bool(self.rng.chance(50))
            }
            Ty::Record(fields) => {
                let fields = fields.clone();
                self.record_literal(&fields, 0)
            }
            Ty::Enum(name) => {
                let name = name.clone();
                self.variant(&name, 0)
            }
            Ty::Array(elem) => {
                let elem = (**elem).clone();
                self.constructs.insert("array_literal");
                let items = (0..1 + self.rng.below(2)).map(|_| self.leaf(&elem)).collect();
                Expr::Array(items)
            }
            Ty::Map(key, value) => {
                let (key, value) = ((**key).clone(), (**value).clone());
                self.map_leaf(&key, &value)
            }
            Ty::Option(inner) => {
                let inner = (**inner).clone();
                self.constructs.insert("option_some");
                Expr::Some(Box::new(self.leaf(&inner)))
            }
            Ty::Fun(params, ret) => {
                let (params, ret) = (params.clone(), (**ret).clone());
                self.lambda(params, ret, 0)
            }
        }
    }

    /// `map.insert(map.new(), k, v)` with one or two entries. The entries give the map its key and value types, so
    /// the expression has a type on its own.
    fn map_leaf(&mut self, key: &Ty, value: &Ty) -> Expr {
        self.import("std/map");
        self.constructs.insert("map_new");
        let mut map = Expr::Call("map.new", vec![]);
        for _ in 0..(1 + self.rng.below(2)) {
            self.constructs.insert("map_insert");
            let k = self.leaf(key);
            let v = self.leaf(value);
            map = Expr::Call("map.insert", vec![map, k, v]);
        }
        map
    }

    fn import(&mut self, path: &'static str) {
        self.constructs.insert("import");
        if !self.imports.contains(&path) {
            self.imports.push(path);
        }
    }

    /// The key type of a map: `int` or `string`.
    fn key_ty(&mut self) -> Ty {
        if self.rng.chance(50) {
            Ty::Int
        } else {
            Ty::Str
        }
    }

    /// An index into an array: mostly a small literal, so most reads are in range.
    fn index(&mut self, depth: u32) -> Expr {
        if self.rng.chance(85) {
            Expr::Int(self.rng.below(3))
        } else {
            self.expr(&Ty::Int, depth)
        }
    }

    /// An array, map or option of `ty` (always), or a read of a scalar `ty` from an array or a map, or `None` for
    /// records, enums and functions.
    fn collection(&mut self, ty: &Ty, depth: u32) -> Option<Expr> {
        let d = depth.saturating_sub(1);
        match ty {
            Ty::Array(elem) => {
                let elem = (**elem).clone();
                if self.rng.chance(50) {
                    self.constructs.insert("array_literal");
                    let n = 1 + self.rng.below(3);
                    let items = (0..n).map(|_| self.expr(&elem, d)).collect();
                    Some(Expr::Array(items))
                } else {
                    self.constructs.insert("array_append");
                    let xs = self.expr(ty, d);
                    let value = self.expr(&elem, d);
                    Some(Expr::Call("append", vec![xs, value]))
                }
            }
            Ty::Map(key, value) => {
                let (key, value) = ((**key).clone(), (**value).clone());
                self.import("std/map");
                if self.rng.chance(60) {
                    self.constructs.insert("map_insert");
                    let base = self.expr(ty, d);
                    let k = self.expr(&key, d);
                    let v = self.expr(&value, d);
                    Some(Expr::Call("map.insert", vec![base, k, v]))
                } else {
                    self.constructs.insert("map_remove");
                    let base = self.expr(ty, d);
                    let k = self.expr(&key, d);
                    Some(Expr::Call("map.remove", vec![base, k]))
                }
            }
            Ty::Option(inner) => {
                let inner = (**inner).clone();
                if self.rng.chance(50) {
                    self.constructs.insert("option_some");
                    Some(Expr::Some(Box::new(self.expr(&inner, d))))
                } else {
                    self.import("std/map");
                    self.constructs.insert("map_get");
                    let key = self.key_ty();
                    let map = self.expr(&Ty::Map(Box::new(key.clone()), Box::new(inner)), d);
                    let k = self.expr(&key, d);
                    Some(Expr::Call("map.get", vec![map, k]))
                }
            }
            Ty::Record(_) | Ty::Enum(_) | Ty::Fun(_, _) => None,
            scalar => Some(self.scalar_read(scalar, d)),
        }
    }

    /// A read of a scalar `ty`: an element of an array, the length of an array (`int`), a membership test on a map
    /// (`bool`), `map.get_or`, or a call of a function value.
    fn scalar_read(&mut self, ty: &Ty, d: u32) -> Expr {
        match self.rng.below(5) {
            0 => {
                self.constructs.insert("array_index");
                let arr = self.expr(&Ty::Array(Box::new(ty.clone())), d);
                let index = self.index(d);
                Expr::Index(Box::new(arr), Box::new(index))
            }
            1 if *ty == Ty::Int => {
                self.constructs.insert("array_len");
                let elem = self.scalar();
                let arr = self.expr(&Ty::Array(Box::new(elem)), d);
                Expr::Call("len", vec![arr])
            }
            1 if *ty == Ty::Bool => {
                self.import("std/map");
                self.constructs.insert("map_has");
                let key = self.key_ty();
                let value = self.scalar();
                let map = self.expr(&Ty::Map(Box::new(key.clone()), Box::new(value)), d);
                let k = self.expr(&key, d);
                Expr::Call("map.has", vec![map, k])
            }
            2 => {
                self.import("std/map");
                self.constructs.insert("map_get_or");
                let key = self.key_ty();
                let map = self.expr(&Ty::Map(Box::new(key.clone()), Box::new(ty.clone())), d);
                let k = self.expr(&key, d);
                let default = self.expr(ty, d);
                Expr::Call("map.get_or", vec![map, k, default])
            }
            _ => {
                self.constructs.insert("closure_call");
                let f = self.expr(&Ty::Fun(vec![Ty::Int], Box::new(ty.clone())), d);
                let arg = self.expr(&Ty::Int, d);
                Expr::Apply(Box::new(f), vec![arg])
            }
        }
    }

    /// A lambda with parameters of the given types; its body is an expression of the result type. It sees the
    /// variables in scope when it is made.
    fn lambda(&mut self, params: Vec<Ty>, ret: Ty, depth: u32) -> Expr {
        self.constructs.insert("lambda");
        let saved = self.scope.len();
        let mut named = Vec::new();
        for ty in params {
            let name = self.fresh_name();
            self.scope.push((name.clone(), ty.clone()));
            named.push((name, ty));
        }
        let body = self.expr(&ret, depth.saturating_sub(1));
        self.scope.truncate(saved);
        Expr::Lambda(named, ret, Box::new(body))
    }

    /// A call of a generated function whose result is `ty`, if there is one.
    fn fn_call(&mut self, ty: &Ty, depth: u32) -> Option<Expr> {
        let candidates: Vec<Sig> = self.fns.iter().filter(|s| s.ret == *ty).cloned().collect();
        if candidates.is_empty() {
            return None;
        }
        self.constructs.insert("fn_call");
        let sig = self.rng.pick(&candidates).clone();
        let d = depth.saturating_sub(1);
        let mut args = Vec::new();
        for (i, param) in sig.params.iter().enumerate() {
            if i == 0 && sig.bounded {
                args.push(Expr::Int(self.rng.below(40)));
            } else {
                args.push(self.expr(param, d));
            }
        }
        Some(Expr::FnCall(sig.name.clone(), args))
    }

    /// A value written down with its type (a `let`, a `var`, a function's result): `None` is allowed there.
    fn top(&mut self, ty: &Ty) -> Expr {
        if matches!(ty, Ty::Option(_)) && self.rng.chance(30) {
            self.constructs.insert("option_none");
            return Expr::None;
        }
        self.expr(ty, 3)
    }

    /// A variant of the enum `enum_name`, with payload expressions of its payload types.
    fn variant(&mut self, enum_name: &str, depth: u32) -> Expr {
        let def = self.enums.iter().find(|d| d.name == enum_name).expect("a declared enum").clone();
        let (name, payload) = self.rng.pick(&def.variants).clone();
        self.constructs.insert("enum_value");
        let args = payload.iter().map(|ty| self.expr(ty, depth.saturating_sub(1))).collect();
        Expr::Variant(name, args)
    }

    /// A `match` of type `ty`: over an enum (some of its variants, with payload names), over an option (`Some` and
    /// `None`, no catch-all), or over an int (literal arms and a guarded name, then a catch-all). The arms never cover
    /// a value twice and the catch-all is never unreachable (a warning, which `check` would report).
    fn match_on(&mut self, ty: &Ty, depth: u32) -> Expr {
        self.constructs.insert("match");
        let saved = self.scope.len();
        let d = depth.saturating_sub(1);
        let mut arms = Vec::new();
        let mut catch_all = true;
        let scrutinee = match self.rng.below(10) {
            0..=3 => {
                let def = self.rng.pick(&self.enums).clone();
                let enum_ty = Ty::Enum(def.name.clone());
                let scrutinee = self.expr(&enum_ty, d);
                self.constructs.insert("match_variant");
                let mut order: Vec<usize> = (0..def.variants.len()).collect();
                self.rng.shuffle(&mut order);
                // A strict subset of the variants: at least one variant is left for the catch-all.
                let count = 1 + self.rng.below(def.variants.len() as u64 - 1) as usize;
                for &v in order.iter().take(count) {
                    let (name, payload) = def.variants[v].clone();
                    let arm_saved = self.scope.len();
                    let mut subs = Vec::new();
                    for ty in &payload {
                        if self.rng.chance(50) {
                            self.constructs.insert("match_payload");
                            let bound = self.fresh_name();
                            self.scope.push((bound.clone(), ty.clone()));
                            subs.push(Pat::Bind(bound));
                        } else {
                            subs.push(Pat::Wild);
                        }
                    }
                    let body = self.expr(ty, d);
                    self.scope.truncate(arm_saved);
                    arms.push(Arm { pat: Pat::Variant(name, subs), guard: None, body });
                }
                scrutinee
            }
            4..=5 => {
                self.constructs.insert("match_option");
                catch_all = false;
                let inner = self.scalar();
                let scrutinee = self.expr(&Ty::Option(Box::new(inner.clone())), d);
                let arm_saved = self.scope.len();
                let bound = self.fresh_name();
                self.scope.push((bound.clone(), inner));
                let body = self.expr(ty, d);
                self.scope.truncate(arm_saved);
                arms.push(Arm { pat: Pat::Variant("Some".into(), vec![Pat::Bind(bound)]), guard: None, body });
                let body = self.expr(ty, d);
                arms.push(Arm { pat: Pat::Variant("None".into(), Vec::new()), guard: None, body });
                scrutinee
            }
            _ => {
                self.constructs.insert("match_int");
                let scrutinee = self.expr(&Ty::Int, d);
                let mut used = Vec::new();
                for _ in 0..(1 + self.rng.below(3)) {
                    let value = self.rng.below(10);
                    if used.contains(&value) {
                        continue;
                    }
                    used.push(value);
                    let body = self.expr(ty, d);
                    arms.push(Arm { pat: Pat::Int(value), guard: None, body });
                }
                // A name with a guard: it binds the scrutinee, and the arm does not cover every value.
                self.constructs.insert("match_guard");
                let arm_saved = self.scope.len();
                let bound = self.fresh_name();
                self.scope.push((bound.clone(), Ty::Int));
                let guard = self.expr(&Ty::Bool, d);
                let body = self.expr(ty, d);
                self.scope.truncate(arm_saved);
                arms.push(Arm { pat: Pat::Bind(bound), guard: Some(guard), body });
                scrutinee
            }
        };
        if catch_all {
            let body = self.expr(ty, d);
            arms.push(Arm { pat: Pat::Wild, guard: None, body });
        }
        self.scope.truncate(saved);
        Expr::Match(Box::new(scrutinee), arms)
    }

    /// A record literal of `fields`, each field an expression of its type.
    fn record_literal(&mut self, fields: &[(String, Ty)], depth: u32) -> Expr {
        self.constructs.insert("record_literal");
        let values = fields.iter().map(|(name, ty)| (name.clone(), self.expr(ty, depth))).collect();
        Expr::Record(values)
    }

    /// `{record with name = value}` for a record type `ty`.
    fn with(&mut self, ty: &Ty, depth: u32) -> Expr {
        self.constructs.insert("record_with");
        let Ty::Record(fields) = ty else { unreachable!("with takes a record type") };
        let (name, field_ty) = self.rng.pick(fields).clone();
        let base = self.expr(ty, depth - 1);
        let value = self.expr(&field_ty, depth - 1);
        Expr::With(Box::new(base), name, Box::new(value))
    }

    /// `(record).name` of a scalar type `ty`, the record having one more field.
    fn field(&mut self, ty: &Ty, depth: u32) -> Expr {
        self.constructs.insert("record_field");
        let start = self.rng.below(FIELDS.len() as u64) as usize;
        let name = FIELDS[start].to_string();
        let other = FIELDS[(start + 1) % FIELDS.len()].to_string();
        let other_ty = self.scalar();
        let record = Ty::Record(vec![(name.clone(), ty.clone()), (other, other_ty)]);
        Expr::Field(Box::new(self.expr(&record, depth - 1)), name)
    }

    fn scalar(&mut self) -> Ty {
        self.rng.pick(&[Ty::Int, Ty::Float, Ty::Str, Ty::Bool, Ty::Vec(2), Ty::Vec(4)]).clone()
    }

    /// A type for a `let`: a scalar, a record of two or three scalar fields, an array or map of scalars, an enum,
    /// or a function of one int.
    fn any_ty(&mut self) -> Ty {
        if self.rng.chance(30) {
            let start = self.rng.below(FIELDS.len() as u64) as usize;
            let n = 2 + self.rng.below(2) as usize;
            let fields = (0..n).map(|i| (FIELDS[(start + i) % FIELDS.len()].to_string(), self.scalar())).collect();
            return Ty::Record(fields);
        }
        if self.rng.chance(15) {
            return Ty::Array(Box::new(self.scalar()));
        }
        if self.rng.chance(15) {
            let key = self.key_ty();
            let value = self.scalar();
            return Ty::Map(Box::new(key), Box::new(value));
        }
        if self.rng.chance(10) {
            return Ty::Fun(vec![Ty::Int], Box::new(self.scalar()));
        }
        if !self.enums.is_empty() && self.rng.chance(25) {
            let name = self.rng.pick(&self.enums).name.clone();
            return Ty::Enum(name);
        }
        self.scalar()
    }

    /// A parameter list (up to two parameters, each a scalar or a function of one int); the parameters are pushed to
    /// the scope.
    fn params(&mut self) -> Vec<(String, Ty)> {
        let n = self.rng.below(3);
        let mut params = Vec::new();
        for _ in 0..n {
            let ty = if self.rng.chance(25) { Ty::Fun(vec![Ty::Int], Box::new(self.scalar())) } else { self.scalar() };
            let name = self.fresh_name();
            self.scope.push((name.clone(), ty.clone()));
            params.push((name, ty));
        }
        params
    }

    fn sig_of(name: &str, params: &[(String, Ty)], ret: &Ty, bounded: bool) -> Sig {
        Sig {
            name: name.to_string(),
            params: params.iter().map(|(_, t)| t.clone()).collect(),
            ret: ret.clone(),
            bounded,
        }
    }

    /// One top-level function (or, for mutual recursion, two). Each is generated before the functions that call it, so
    /// the calls end.
    fn function(&mut self) -> Vec<FnDef> {
        match self.rng.below(7) {
            0..=2 => vec![self.plain_fn()],
            3 => vec![self.option_fn()],
            4 => vec![self.try_fn()],
            5 => vec![self.tail_fn()],
            _ => self.mutual_fns(),
        }
    }

    /// A function with a scalar or a function result; its body may bind one value.
    fn plain_fn(&mut self) -> FnDef {
        self.constructs.insert("fn_def");
        let name = self.fresh_fn();
        let saved = self.scope.len();
        let params = self.params();
        let ret = if self.rng.chance(70) {
            self.scalar()
        } else {
            self.constructs.insert("closure_return");
            Ty::Fun(vec![Ty::Int], Box::new(Ty::Int))
        };
        let body = if self.rng.chance(50) {
            let ty = self.scalar();
            let value = self.expr(&ty, 2);
            let bound = self.fresh_name();
            self.scope.push((bound.clone(), ty.clone()));
            vec![Stmt::Let(bound, ty, value)]
        } else {
            Vec::new()
        };
        let tail = self.expr(&ret, 3);
        self.scope.truncate(saved);
        self.fns.push(Self::sig_of(&name, &params, &ret, false));
        FnDef { name, params, ret, body, tail }
    }

    /// A function returning an `Option` of a scalar.
    fn option_fn(&mut self) -> FnDef {
        self.constructs.insert("fn_def");
        let name = self.fresh_fn();
        let saved = self.scope.len();
        let params = self.params();
        let ret = Ty::Option(Box::new(self.scalar()));
        let tail = self.top(&ret);
        self.scope.truncate(saved);
        self.fns.push(Self::sig_of(&name, &params, &ret, false));
        FnDef { name, params, ret, body: Vec::new(), tail }
    }

    /// A function that takes the value of an `Option`-returning function with `try` and returns `Some` of it. Without
    /// such a callee, it is an `option_fn`.
    fn try_fn(&mut self) -> FnDef {
        let callees: Vec<Sig> =
            self.fns.iter().filter(|s| matches!(s.ret, Ty::Option(_)) && !s.bounded).cloned().collect();
        if callees.is_empty() {
            return self.option_fn();
        }
        self.constructs.insert("fn_def");
        self.constructs.insert("try");
        let name = self.fresh_fn();
        let saved = self.scope.len();
        let params = self.params();
        let callee = self.rng.pick(&callees).clone();
        let Ty::Option(inner) = callee.ret.clone() else { unreachable!("filtered to options") };
        let args: Vec<Expr> = callee.params.iter().map(|p| self.expr(p, 2)).collect();
        let bound = self.fresh_name();
        let value_ty = (*inner).clone();
        let body = vec![Stmt::Let(
            bound.clone(),
            value_ty.clone(),
            Expr::Try(Box::new(Expr::FnCall(callee.name.clone(), args))),
        )];
        self.scope.push((bound, value_ty.clone()));
        let tail = Expr::Some(Box::new(self.expr(&value_ty, 3)));
        self.scope.truncate(saved);
        let ret = Ty::Option(Box::new(value_ty));
        self.fns.push(Self::sig_of(&name, &params, &ret, false));
        FnDef { name, params, ret, body, tail }
    }

    /// A tail-recursive function of a count and an accumulator: `if n <= 0 then acc else f(n - 1, acc + step) end`.
    fn tail_fn(&mut self) -> FnDef {
        self.constructs.insert("fn_def");
        self.constructs.insert("tail_recursion");
        let name = self.fresh_fn();
        let saved = self.scope.len();
        let n = self.fresh_name();
        let acc = self.fresh_name();
        self.scope.push((n.clone(), Ty::Int));
        self.scope.push((acc.clone(), Ty::Int));
        let step = self.expr(&Ty::Int, 2);
        self.scope.truncate(saved);
        let tail = Self::countdown(&name, &n, &acc, step);
        let params = vec![(n, Ty::Int), (acc, Ty::Int)];
        self.fns.push(Self::sig_of(&name, &params, &Ty::Int, true));
        FnDef { name, params, ret: Ty::Int, body: Vec::new(), tail }
    }

    /// `if n <= 0 then acc else target(n - 1, acc + step) end`.
    fn countdown(target: &str, n: &str, acc: &str, step: Expr) -> Expr {
        let finished = Expr::Bin("<=", Box::new(Expr::Var(n.into())), Box::new(Expr::Int(0)));
        let next_n = Expr::Bin("-", Box::new(Expr::Var(n.into())), Box::new(Expr::Int(1)));
        let next_acc = Expr::Bin("+", Box::new(Expr::Var(acc.into())), Box::new(step));
        Expr::If(
            Box::new(finished),
            Box::new(Expr::Var(acc.into())),
            Box::new(Expr::FnCall(target.into(), vec![next_n, next_acc])),
        )
    }

    /// Two functions that call each other in tail position, each counting down from its count.
    fn mutual_fns(&mut self) -> Vec<FnDef> {
        self.constructs.insert("fn_def");
        self.constructs.insert("mutual_recursion");
        let names = [self.fresh_fn(), self.fresh_fn()];
        let mut defs = Vec::new();
        for i in 0..2 {
            let saved = self.scope.len();
            let n = self.fresh_name();
            let acc = self.fresh_name();
            self.scope.push((n.clone(), Ty::Int));
            self.scope.push((acc.clone(), Ty::Int));
            let step = self.expr(&Ty::Int, 2);
            self.scope.truncate(saved);
            let tail = Self::countdown(&names[1 - i], &n, &acc, step);
            defs.push(FnDef {
                name: names[i].clone(),
                params: vec![(n, Ty::Int), (acc, Ty::Int)],
                ret: Ty::Int,
                body: Vec::new(),
                tail,
            });
        }
        for def in &defs {
            self.fns.push(Self::sig_of(&def.name, &def.params, &Ty::Int, true));
        }
        defs
    }

    /// A statement of a block: an `if`, a `while`, a `for`, or a `let` or `print`. `in_loop` allows `break` and
    /// `continue`.
    fn stmt(&mut self, depth: u32, in_loop: bool) -> Stmt {
        let roll = self.rng.below(10);
        let d = depth.saturating_sub(1);
        if depth > 0 && roll < 2 {
            self.constructs.insert("if");
            let cond = self.expr(&Ty::Bool, 2);
            let body = if in_loop && self.rng.chance(40) {
                vec![self.jump()]
            } else {
                let n = 1 + self.rng.below(2) as usize;
                self.block(d, in_loop, n)
            };
            return Stmt::If(cond, body);
        }
        if depth > 0 && roll < 4 {
            self.constructs.insert("while");
            let counter = self.fresh_name();
            let bound = 1 + self.rng.below(4);
            let n = 1 + self.rng.below(3) as usize;
            let body = self.block(d, true, n);
            return Stmt::While(counter, bound, body);
        }
        if depth > 0 && roll < 6 {
            return self.for_loop(d);
        }
        let ty = self.any_ty();
        if self.rng.chance(50) {
            self.constructs.insert("let");
            let value = self.top(&ty);
            let name = self.fresh_name();
            self.scope.push((name.clone(), ty.clone()));
            Stmt::Let(name, ty, value)
        } else {
            self.constructs.insert("print");
            Stmt::Print(self.expr(&ty, 3))
        }
    }

    /// `break` or `continue`.
    fn jump(&mut self) -> Stmt {
        if self.rng.chance(50) {
            self.constructs.insert("break");
            Stmt::Break
        } else {
            self.constructs.insert("continue");
            Stmt::Continue
        }
    }

    /// `n` statements in a block; the variables they bind are out of scope after it.
    fn block(&mut self, depth: u32, in_loop: bool, n: usize) -> Vec<Stmt> {
        let saved = self.scope.len();
        let stmts = (0..n).map(|_| self.stmt(depth, in_loop)).collect();
        self.scope.truncate(saved);
        stmts
    }

    /// A `for` over a range, an array of scalars or the entries of a map; the loop variables are in scope in the body.
    fn for_loop(&mut self, d: u32) -> Stmt {
        let saved = self.scope.len();
        let (pat, iter, bindings) = match self.rng.below(3) {
            0 => {
                self.constructs.insert("for_range");
                let name = self.fresh_name();
                let range = Expr::Call("range", vec![Expr::Int(self.rng.below(3)), Expr::Int(self.rng.below(5))]);
                (ForPat::Name(name.clone()), range, vec![(name, Ty::Int)])
            }
            1 => {
                self.constructs.insert("for_array");
                let elem = self.scalar();
                let iter = self.expr(&Ty::Array(Box::new(elem.clone())), d);
                let name = self.fresh_name();
                (ForPat::Name(name.clone()), iter, vec![(name, elem)])
            }
            _ => {
                self.constructs.insert("for_map");
                let key = self.key_ty();
                let value = self.scalar();
                let iter = self.expr(&Ty::Map(Box::new(key.clone()), Box::new(value.clone())), d);
                let k = self.fresh_name();
                let v = self.fresh_name();
                (ForPat::Pair(k.clone(), v.clone()), iter, vec![(k, key), (v, value)])
            }
        };
        self.scope.extend(bindings);
        let n = 1 + self.rng.below(3) as usize;
        let body = self.block(d, true, n);
        self.scope.truncate(saved);
        Stmt::For(pat, iter, body)
    }
}

/// The program of `seed`: a few enums and functions, and a `main` of `let`s, `var`s, `print`s and loops. Each printed
/// value is a difference the two backends would show.
pub fn generate(seed: u64) -> Program {
    let mut gen = Gen {
        rng: Rng::new(seed),
        scope: Vec::new(),
        constructs: BTreeSet::new(),
        next_name: 0,
        enums: Vec::new(),
        imports: Vec::new(),
        mutable: Vec::new(),
        fns: Vec::new(),
    };
    let mut module = Module::default();
    for i in 0..(1 + gen.rng.below(2)) {
        gen.constructs.insert("enum_def");
        let mut variants = Vec::new();
        for j in 0..(2 + gen.rng.below(2)) {
            let payload: Vec<Ty> = (0..gen.rng.below(3)).map(|_| gen.scalar()).collect();
            if !payload.is_empty() {
                gen.constructs.insert("enum_payload");
            }
            variants.push((format!("E{i}V{j}"), payload));
        }
        let def = EnumDef { name: format!("E{i}"), variants };
        gen.enums.push(def.clone());
        module.enums.push(def);
    }
    for _ in 0..gen.rng.below(4) {
        let defs = gen.function();
        module.fns.extend(defs);
    }
    for _ in 0..(3 + gen.rng.below(10)) {
        let roll = gen.rng.below(10);
        let arrays: Vec<(String, Ty)> =
            gen.mutable.iter().filter(|(_, ty)| matches!(ty, Ty::Array(_))).cloned().collect();
        if roll < 2 && !arrays.is_empty() {
            gen.constructs.insert("array_assign");
            let (name, ty) = gen.rng.pick(&arrays).clone();
            let Ty::Array(elem) = ty else { unreachable!("filtered to arrays") };
            let index = gen.index(0);
            let value = gen.expr(&elem, 3);
            module.main.push(Stmt::AssignIndex(name, index, value));
            continue;
        }
        if (6..8).contains(&roll) {
            module.main.push(gen.stmt(2, false));
            continue;
        }
        let ty = gen.any_ty();
        if roll < 4 {
            gen.constructs.insert("var");
            let value = gen.top(&ty);
            let name = gen.fresh_name();
            module.main.push(Stmt::Var(name.clone(), ty.clone(), value));
            gen.mutable.push((name.clone(), ty.clone()));
            gen.scope.push((name, ty));
        } else if gen.rng.chance(60) {
            gen.constructs.insert("let");
            let value = gen.top(&ty);
            let name = gen.fresh_name();
            module.main.push(Stmt::Let(name.clone(), ty.clone(), value));
            gen.scope.push((name, ty));
        } else {
            gen.constructs.insert("print");
            let value = gen.expr(&ty, 3);
            module.main.push(Stmt::Print(value));
        }
    }
    module.imports = gen.imports.clone();
    let source = render(&module);
    Program { module, source, constructs: gen.constructs }
}
