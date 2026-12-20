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
    /// A variant with one sub-pattern per payload field.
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
    /// `(a).name`.
    Field(Box<Expr>, String),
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
}

/// A whole program: its imports, its enums and the body of `pub fn main()`.
#[derive(Clone, Debug, Default)]
pub struct Module {
    pub imports: Vec<&'static str>,
    pub enums: Vec<EnumDef>,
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
    out.push_str("pub fn main()\n");
    for stmt in &module.main {
        match stmt {
            Stmt::Let(name, ty, value) => {
                out.push_str(&format!("  let {name}: {} = {}\n", ty.render(), render_expr(value)));
            }
            Stmt::Var(name, ty, value) => {
                out.push_str(&format!("  var {name}: {} = {}\n", ty.render(), render_expr(value)));
            }
            Stmt::AssignIndex(name, index, value) => {
                out.push_str(&format!("  {name}[{}] = {}\n", render_expr(index), render_expr(value)));
            }
            Stmt::Print(value) => out.push_str(&format!("  print({})\n", render_expr(value))),
        }
    }
    out.push_str("end\n");
    out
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
}

const TEXTS: [&str; 8] = ["a", "b c", "x", "\\n", "\\t", "\\\"", "\\\\", "\\u{2713}"];

impl Gen {
    fn fresh_name(&mut self) -> String {
        self.next_name += 1;
        format!("v{}", self.next_name)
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
        if !matches!(ty, Ty::Array(_) | Ty::Map(_, _)) && self.rng.chance(20) {
            if let Some(e) = self.collection(ty, depth) {
                return e;
            }
        }
        if self.rng.chance(15) {
            return self.field(ty, depth);
        }
        match ty {
            Ty::Record(_) => unreachable!("records are handled above"),
            Ty::Enum(_) => unreachable!("enums are handled above"),
            Ty::Array(_) | Ty::Map(_, _) => self.collection(ty, depth).expect("arrays and maps always have a form"),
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
                    let divisor = if self.rng.chance(80) {
                        Expr::Int(1 + self.rng.below(7))
                    } else {
                        self.expr(ty, depth - 1)
                    };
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

    /// An array or map of `ty` (an array literal, `append`, `map.insert`, `map.remove`), or a read of a scalar `ty`
    /// from an array or a map; `None` for records and enums.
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
            Ty::Record(_) | Ty::Enum(_) => None,
            scalar => Some(self.scalar_read(scalar, d)),
        }
    }

    /// A read of a scalar `ty`: an element of an array, the length of an array (`int`), a membership test on a map
    /// (`bool`), or `map.get_or`.
    fn scalar_read(&mut self, ty: &Ty, d: u32) -> Expr {
        match self.rng.below(4) {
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
            _ => {
                self.import("std/map");
                self.constructs.insert("map_get_or");
                let key = self.key_ty();
                let map = self.expr(&Ty::Map(Box::new(key.clone()), Box::new(ty.clone())), d);
                let k = self.expr(&key, d);
                let default = self.expr(ty, d);
                Expr::Call("map.get_or", vec![map, k, default])
            }
        }
    }

    /// A variant of the enum `enum_name`, with payload expressions of its payload types.
    fn variant(&mut self, enum_name: &str, depth: u32) -> Expr {
        let def = self.enums.iter().find(|d| d.name == enum_name).expect("a declared enum").clone();
        let (name, payload) = self.rng.pick(&def.variants).clone();
        self.constructs.insert("enum_value");
        let args = payload.iter().map(|ty| self.expr(ty, depth.saturating_sub(1))).collect();
        Expr::Variant(name, args)
    }

    /// A `match` of type `ty`: over an enum (some of its variants, with payload names), or over an int (literal
    /// arms and a guarded name). A catch-all arm always ends it. The arms never cover a value twice, so none is
    /// unreachable (a warning, which `check` would report).
    fn match_on(&mut self, ty: &Ty, depth: u32) -> Expr {
        self.constructs.insert("match");
        let saved = self.scope.len();
        let mut arms = Vec::new();
        let scrutinee = if !self.enums.is_empty() && self.rng.chance(60) {
            let def = self.rng.pick(&self.enums).clone();
            let enum_ty = Ty::Enum(def.name.clone());
            let scrutinee = self.expr(&enum_ty, depth.saturating_sub(1));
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
                let body = self.expr(ty, depth.saturating_sub(1));
                self.scope.truncate(arm_saved);
                arms.push(Arm { pat: Pat::Variant(name, subs), guard: None, body });
            }
            scrutinee
        } else {
            self.constructs.insert("match_int");
            let scrutinee = self.expr(&Ty::Int, depth.saturating_sub(1));
            let mut used = Vec::new();
            for _ in 0..(1 + self.rng.below(3)) {
                let value = self.rng.below(10);
                if used.contains(&value) {
                    continue;
                }
                used.push(value);
                let body = self.expr(ty, depth.saturating_sub(1));
                arms.push(Arm { pat: Pat::Int(value), guard: None, body });
            }
            // A name with a guard: it binds the scrutinee, and the arm does not cover every value.
            self.constructs.insert("match_guard");
            let arm_saved = self.scope.len();
            let bound = self.fresh_name();
            self.scope.push((bound.clone(), Ty::Int));
            let guard = self.expr(&Ty::Bool, depth.saturating_sub(1));
            let body = self.expr(ty, depth.saturating_sub(1));
            self.scope.truncate(arm_saved);
            arms.push(Arm { pat: Pat::Bind(bound), guard: Some(guard), body });
            scrutinee
        };
        let body = self.expr(ty, depth.saturating_sub(1));
        arms.push(Arm { pat: Pat::Wild, guard: None, body });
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
        self.rng.pick(&[Ty::Int, Ty::Float, Ty::Str, Ty::Bool]).clone()
    }

    /// A type for a `let`: a scalar, or a record of two or three scalar fields.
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
        if !self.enums.is_empty() && self.rng.chance(25) {
            let name = self.rng.pick(&self.enums).name.clone();
            return Ty::Enum(name);
        }
        self.scalar()
    }
}

/// The program of `seed`: a `main` of a few `let`s and `print`s, each printed value a difference the two backends
/// would show.
pub fn generate(seed: u64) -> Program {
    let mut gen = Gen {
        rng: Rng::new(seed),
        scope: Vec::new(),
        constructs: BTreeSet::new(),
        next_name: 0,
        enums: Vec::new(),
        imports: Vec::new(),
        mutable: Vec::new(),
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
    for _ in 0..(3 + gen.rng.below(10)) {
        let roll = gen.rng.below(10);
        let arrays: Vec<(String, Ty)> = gen.mutable.iter().filter(|(_, ty)| matches!(ty, Ty::Array(_))).cloned().collect();
        if roll < 2 && !arrays.is_empty() {
            gen.constructs.insert("array_assign");
            let (name, ty) = gen.rng.pick(&arrays).clone();
            let Ty::Array(elem) = ty else { unreachable!("filtered to arrays") };
            let index = gen.index(0);
            let value = gen.expr(&elem, 3);
            module.main.push(Stmt::AssignIndex(name, index, value));
            continue;
        }
        let ty = gen.any_ty();
        let value = gen.expr(&ty, 3);
        if roll < 4 {
            gen.constructs.insert("var");
            let name = gen.fresh_name();
            module.main.push(Stmt::Var(name.clone(), ty.clone(), value));
            gen.mutable.push((name.clone(), ty.clone()));
            gen.scope.push((name, ty));
        } else if gen.rng.chance(60) {
            gen.constructs.insert("let");
            let name = gen.fresh_name();
            module.main.push(Stmt::Let(name.clone(), ty.clone(), value));
            gen.scope.push((name, ty));
        } else {
            gen.constructs.insert("print");
            module.main.push(Stmt::Print(value));
        }
    }
    module.imports = gen.imports.clone();
    let source = render(&module);
    Program { module, source, constructs: gen.constructs }
}
