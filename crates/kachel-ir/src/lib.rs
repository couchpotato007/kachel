//! The typed IR: lowering from the checked model (`lower`) and a tree-walking interpreter (`run`).

mod interp;
mod json;
mod lower;
mod re;
pub mod signal;

use std::rc::Rc;

pub use interp::{run, ElementValue, Frame, Panic, Session, Value};
pub use json::{decode_props, to_json_value};
pub use kachel_sema::{Builtin, JsonEnum, JsonSchema, JsonShape, Ty};
pub use kachel_std::Native;
pub use kachel_syntax::ast::BinOp;
pub use lower::lower;

use kachel_diag::Span;

/// Index of a function in `Program::functions`.
pub type FnId = usize;

/// A whole program. Functions are never removed, so ids stay valid.
#[derive(Debug, Clone)]
pub struct Program {
    pub functions: Vec<Function>,
    /// The number of top-level `let` globals.
    pub global_count: usize,
    /// One initializer per global, in declaration order: (global index, function that computes it).
    pub inits: Vec<(usize, FnId)>,
    /// The `pub fn main()` with no parameters, if the program has one.
    pub main: Option<FnId>,
    /// The enums of the program. A variant value names its enum by the index here.
    pub enums: Vec<EnumDef>,
    /// The `test` blocks of all packages, in package order, then file, then position (SPEC 11.1).
    pub tests: Vec<Test>,
    /// The components of all packages, in global item order (SPEC 10.1). Their `function` is the global item id.
    pub components: Vec<Component>,
}

/// A component (SPEC 10.1): its function takes the props record and returns the `Element` it builds.
#[derive(Debug, Clone)]
pub struct Component {
    pub name: String,
    /// The function of the component (its global item id).
    pub function: FnId,
    /// The props in declaration order.
    pub props: Vec<Prop>,
    /// The JSON schema of the props record (ADR 0020), if every prop satisfies `serde`.
    pub schema: Option<JsonSchema>,
}

/// One prop of a component: its name and, if it is optional, the function that computes its default (no parameters).
#[derive(Debug, Clone)]
pub struct Prop {
    pub name: Rc<str>,
    pub default: Option<FnId>,
}

/// What an element builds (SPEC 10.1): a built-in, or a component by its function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementKind {
    Text,
    Row,
    Column,
    Box,
    Button,
    Component(FnId),
}

/// One child of an element, in order (SPEC 10.1). Control flow yields the children of the branch, item or arm it takes.
#[derive(Debug, Clone)]
pub enum Child {
    /// An element expression: one child.
    One(Expr),
    /// `if`: the children of the first branch whose condition holds, else `otherwise`.
    If {
        branches: Vec<(Expr, Vec<Child>)>,
        otherwise: Vec<Child>,
    },
    /// `for`: `pat` binds each item of `iter` in turn, and `body` gives its children. `key` must be different for each
    /// item (E0508 otherwise); `key_span` is where it is.
    For {
        pat: MatchPat,
        iter: Box<Expr>,
        key: Box<Expr>,
        key_span: Span,
        body: Vec<Child>,
    },
    /// `match`: the child of the first arm whose pattern matches and whose guard holds.
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<ChildArm>,
    },
}

/// One arm of a `match` in an element: its pattern (which binds first), its guard and its child.
#[derive(Debug, Clone)]
pub struct ChildArm {
    pub pat: MatchPat,
    pub guard: Option<Expr>,
    pub body: Child,
}

/// One `test` block: its name, its location, and the function that runs its body (no parameters).
#[derive(Debug, Clone)]
pub struct Test {
    pub name: String,
    pub file: String,
    pub span: Span,
    pub function: FnId,
}

/// An enum of the program: its name and its variants by tag, with the number of payload fields of each.
#[derive(Debug, Clone)]
pub struct EnumDef {
    pub name: String,
    /// The global item id of the enum (sema's identity for it, used by `json.decode`).
    pub id: usize,
    /// Whether the enum is declared by the prelude (`Option`, `Result`): `json` treats `Option` specially.
    pub prelude: bool,
    pub variants: Vec<(String, usize)>,
}

#[derive(Debug, Clone)]
pub struct Function {
    pub name: String,
    pub file: String,
    /// Parameters occupy slots `0..params`.
    pub params: usize,
    /// The number of local slots, parameters included.
    pub slots: usize,
    /// For a lambda: the slots that hold its captured values, in the order of the closure's
    /// environment. Empty for a function item.
    pub captures: Vec<usize>,
    pub body: Expr,
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub ty: Ty,
    pub span: Span,
    pub kind: ExprKind,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    /// A `Length` literal, in pixels (M2).
    Length(f64),
    /// A `Duration` literal, in milliseconds (M2).
    Duration(i64),
    /// A `Color` literal as RGBA bytes (M2).
    Color([u8; 4]),
    Str(Vec<StrPart>),
    Bool(bool),
    Unit,
    Local(usize),
    Global(usize),
    Function(FnId),
    /// A lambda value: its function, and the slots of the creating frame whose values it captures
    /// (copied, in order, into its environment).
    Lambda {
        func: FnId,
        captures: Vec<usize>,
    },
    Builtin(Builtin),
    /// An intrinsic of the standard library applied to its arguments.
    Native {
        native: Native,
        args: Vec<Expr>,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    /// A tuple of values, in order.
    Tuple(Vec<Expr>),
    /// An array literal: its elements in order.
    Array(Vec<Expr>),
    /// The element `index` of an array (E0503 when out of bounds).
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
    },
    /// A `for` loop: `pat` binds each element of `iter` in turn (an array, a range or a map's pairs), and
    /// `body` runs. Its value is `()`.
    For {
        pat: MatchPat,
        iter: Box<Expr>,
        body: Box<Expr>,
    },
    /// A record: its fields in source order (evaluated in that order, stored sorted by label).
    Record(Vec<(Rc<str>, Expr)>),
    /// A copy of `base` with the fields replaced. The fields exist in `base` (sema checks it).
    RecordUpdate {
        base: Box<Expr>,
        fields: Vec<(Rc<str>, Expr)>,
    },
    /// The field `label` of a record.
    Field {
        base: Box<Expr>,
        label: Rc<str>,
    },
    /// The item `index` of a tuple (used by destructuring).
    TupleItem {
        base: Box<Expr>,
        index: usize,
    },
    Neg(Box<Expr>),
    Not(Box<Expr>),
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    If {
        cond: Box<Expr>,
        then: Box<Expr>,
        els: Box<Expr>,
    },
    /// Runs `body` while `cond` holds; its value is `()`.
    While {
        cond: Box<Expr>,
        body: Box<Expr>,
    },
    Block {
        stmts: Vec<Stmt>,
        tail: Option<Box<Expr>>,
    },
    /// A variant of enum `enum_id` (an index into `Program::enums`) with its payload, in order.
    Variant {
        enum_id: usize,
        tag: usize,
        args: Vec<Expr>,
    },
    /// `try operand` (SPEC 7): the payload of the variant of `operand` whose tag is `ok_tag` (`Some` or `Ok`).
    /// Any other value (`None`, `Err`) is returned from the enclosing function as it is, which is the same value
    /// in the return type of the same enum.
    Try {
        operand: Box<Expr>,
        ok_tag: usize,
    },
    /// `assert(cond)` called directly: panics with E0504 and the message `assertion failed: TEXT` when `cond` is
    /// false. `text` is the source text of the condition.
    Assert {
        cond: Box<Expr>,
        text: Rc<str>,
    },
    /// `json.decode(arg)` for the type `schema` describes: `Ok(value)` or `Err(message)` (ADR 0020).
    JsonDecode {
        schema: JsonSchema,
        arg: Box<Expr>,
    },
    /// `match`: the first arm whose pattern matches, and whose guard holds, gives the value.
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<Arm>,
    },
    /// An element (SPEC 10.1): its props, evaluated in order, and its children. A component's props are all its
    /// props, sorted by label (the fields of its props record), with the defaults filled in by calls.
    Element {
        kind: ElementKind,
        props: Vec<(Rc<str>, Expr)>,
        children: Vec<Child>,
    },
}

/// One arm of a `match`. Its pattern binds slots of the frame the match is in.
#[derive(Debug, Clone)]
pub struct Arm {
    pub pat: MatchPat,
    pub guard: Option<Expr>,
    pub body: Expr,
}

/// A pattern at run time. Bindings store the matched value in a slot of the frame.
#[derive(Debug, Clone)]
pub enum MatchPat {
    Wild,
    Bind(usize),
    /// An int, string or bool value that must be equal.
    Lit(Value),
    Variant {
        enum_id: usize,
        tag: usize,
        args: Vec<MatchPat>,
    },
    Tuple(Vec<MatchPat>),
    /// The labels the record pattern names, with their patterns.
    Record(Vec<(Rc<str>, MatchPat)>),
}

/// A piece of a string value: fixed text, or a value that is shown in place.
#[derive(Debug, Clone)]
pub enum StrPart {
    Text(Rc<str>),
    Value(Expr),
}

/// One step of a place below a variable: a field, or an element whose index is in a slot.
#[derive(Debug, Clone)]
pub enum PathStep {
    Field(Rc<str>),
    Index(usize),
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Let { slot: usize, value: Expr },
    /// Replaces the value of a `var` slot.
    Assign { slot: usize, value: Expr },
    /// Replaces the part of the value of a `var` slot that `path` names by `value`. The variable then holds an
    /// updated copy, made in place when the copy is not shared (M1 ticket #11). `span` is the assignment, for
    /// panics.
    Update {
        slot: usize,
        path: Vec<PathStep>,
        value: Expr,
        span: Span,
    },
    Expr(Expr),
    Return(Expr),
    Break,
    Continue,
}
