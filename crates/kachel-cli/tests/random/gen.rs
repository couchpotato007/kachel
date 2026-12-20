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
        }
    }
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
}

/// A statement of a block.
#[derive(Clone, Debug)]
pub enum Stmt {
    Let(String, Ty, Expr),
    Print(Expr),
}

/// A whole program: its items (none yet) and the body of `pub fn main()`.
#[derive(Clone, Debug, Default)]
pub struct Module {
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
    let mut out = String::from("pub fn main()\n");
    for stmt in &module.main {
        match stmt {
            Stmt::Let(name, ty, value) => {
                out.push_str(&format!("  let {name}: {} = {}\n", ty.render(), render_expr(value)));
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
    }
}

/// The generator state: the random numbers, the variables in scope, and the constructs used so far.
struct Gen {
    rng: Rng,
    /// Variables in scope, with their types.
    scope: Vec<(String, Ty)>,
    constructs: BTreeSet<&'static str>,
    next_name: u32,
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
        if self.rng.chance(15) {
            return self.field(ty, depth);
        }
        match ty {
            Ty::Record(_) => unreachable!("records are handled above"),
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
        }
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
        self.scalar()
    }
}

/// The program of `seed`: a `main` of a few `let`s and `print`s, each printed value a difference the two backends
/// would show.
pub fn generate(seed: u64) -> Program {
    let mut gen = Gen { rng: Rng::new(seed), scope: Vec::new(), constructs: BTreeSet::new(), next_name: 0 };
    let mut module = Module::default();
    for _ in 0..(3 + gen.rng.below(10)) {
        let ty = gen.any_ty();
        let value = gen.expr(&ty, 3);
        if gen.rng.chance(60) {
            gen.constructs.insert("let");
            let name = gen.fresh_name();
            module.main.push(Stmt::Let(name.clone(), ty.clone(), value));
            gen.scope.push((name, ty));
        } else {
            gen.constructs.insert("print");
            module.main.push(Stmt::Print(value));
        }
    }
    let source = render(&module);
    Program { module, source, constructs: gen.constructs }
}
