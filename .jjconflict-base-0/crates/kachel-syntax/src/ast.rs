//! The abstract syntax tree of one source file. Spans are byte ranges. Every expression, block and
//! binding has a `NodeId`; the ids of one package are dense (`0..node_count`, the files of the package take consecutive ranges), so later passes can keep
//! their per-node data in vectors.

use std::ops::Range;

/// Identifies an expression, block or binding within one package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u32);

#[derive(Debug, Clone, PartialEq)]
pub struct File {
    /// The `import` declarations of the file, in source order.
    pub imports: Vec<Import>,
    pub items: Vec<Item>,
    /// The `test` blocks of the file, in source order (SPEC 4). They are not items: nothing refers to them.
    pub tests: Vec<TestItem>,
    /// The names in the text that the parser skipped after a syntax error (ADR 0087). A use of such a name is not
    /// reported as undefined, because its declaration can be in the skipped text. The empty name stands for an item whose
    /// name is missing: no name is reported then.
    pub skipped: std::collections::BTreeSet<String>,
}

/// `test "name" block end` (SPEC 4): a block that `kachel test` runs. Its body is checked like a function body that
/// returns `()`, and `return` and `var` are not allowed in it.
#[derive(Debug, Clone, PartialEq)]
pub struct TestItem {
    /// The name with escapes decoded.
    pub name: String,
    /// The span of the string literal with the name.
    pub name_span: Range<usize>,
    pub body: Block,
    /// From the `test` keyword to the `end`.
    pub span: Range<usize>,
}

/// `import "path" [as name]`. The package is bound under the last segment of `path`, or under `alias`.
#[derive(Debug, Clone, PartialEq)]
pub struct Import {
    /// The path as written, with escapes decoded.
    pub path: String,
    pub path_span: Range<usize>,
    pub alias: Option<Ident>,
    pub span: Range<usize>,
}

/// The visibility of a top-level item (ADR 0007).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    /// `pub`: visible to importing packages.
    Pub,
    /// No modifier: visible in the whole package.
    Package,
    /// `local`: visible only in its file.
    Local,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Fn(FnItem),
    Let(LetItem),
    Enum(EnumItem),
    Alias(AliasItem),
}

/// `[vis] type Name[a, b] = type`: a structural alias for a type (SPEC 4, 6.2). The parameters are lower-case
/// names, in scope in the body only.
#[derive(Debug, Clone, PartialEq)]
pub struct AliasItem {
    pub vis: Visibility,
    /// The span of the `pub` or `local` keyword, if written.
    pub vis_span: Option<Range<usize>>,
    pub name: Ident,
    pub params: Vec<Ident>,
    pub body: TypeExpr,
    pub span: Range<usize>,
}

/// `[vis] enum Name[a, b] Variant(T, ...) ... end` (SPEC 4, 6.4).
#[derive(Debug, Clone, PartialEq)]
pub struct EnumItem {
    pub vis: Visibility,
    /// The span of the `pub` or `local` keyword, if written.
    pub vis_span: Option<Range<usize>>,
    pub name: Ident,
    /// The type parameters, in order. Their scope is the declaration.
    pub params: Vec<Ident>,
    pub variants: Vec<Variant>,
    pub span: Range<usize>,
}

/// One variant of an enum: its name and its payload fields (none for a variant without payload).
#[derive(Debug, Clone, PartialEq)]
pub struct Variant {
    pub name: Ident,
    pub fields: Vec<VariantField>,
    pub span: Range<usize>,
}

/// One payload field of a variant: an optional name (documentation only) and its type.
#[derive(Debug, Clone, PartialEq)]
pub struct VariantField {
    pub name: Option<Ident>,
    pub ty: TypeExpr,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Ident {
    pub name: String,
    pub span: Range<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FnItem {
    pub vis: Visibility,
    /// The span of the `pub` or `local` keyword, if written.
    pub vis_span: Option<Range<usize>>,
    pub name: Ident,
    pub params: Vec<Param>,
    /// The end of the parameter list, just after `)`.
    pub params_end: usize,
    pub ret: Option<TypeExpr>,
    /// The `where` clause after the return type, in source order (SPEC 6.5).
    pub where_clause: Vec<WhereConstraint>,
    /// The end of the signature: after the return type if there is one, else after `)`.
    pub sig_end: usize,
    pub body: Block,
    pub span: Range<usize>,
    /// Set for a `component` (SPEC 10.1). Its `body` then starts with a `let` that binds the props, and its
    /// `params` is the one parameter `<props>` (see `COMPONENT_PARAM`), annotated with the props type if one is
    /// written; `ret` is `Element`.
    pub component: Option<ComponentSpec>,
    /// Whether the head has a syntax error that leaves its parameters unknown (ADR 0087). The body is checked with the
    /// parameters that were read; for its uses the function has the type of an error node.
    pub unfinished: bool,
}

/// The name of the one parameter of a component: the record of its props. It is not a valid identifier, so
/// no written name can refer to it.
pub const COMPONENT_PARAM: &str = "<props>";

/// The props of a component (SPEC 10.1): `component Name({a, b = expr}: type)`. The props are fields of the record
/// the component is called with; a prop with a default is optional.
#[derive(Debug, Clone, PartialEq)]
pub struct ComponentSpec {
    /// The props in declaration order.
    pub props: Vec<PropDecl>,
}

/// One prop of a component: its name and, if it is optional, its default expression.
#[derive(Debug, Clone, PartialEq)]
pub struct PropDecl {
    pub name: Ident,
    pub default: Option<Expr>,
}

/// One constraint of a `where` clause: `ord a` (SPEC 4). `class` is the constraint name, `var` the type
/// variable it applies to.
#[derive(Debug, Clone, PartialEq)]
pub struct WhereConstraint {
    pub class: Ident,
    pub var: Ident,
    pub span: Range<usize>,
}

/// `[vis] let x [: type] = value`, or package state (ADR 0090): `[vis] state x = value` and `[vis] derived x = value`.
#[derive(Debug, Clone, PartialEq)]
pub struct LetItem {
    /// Set for package state. Its pattern then binds one name.
    pub reactive: Option<ReactiveKind>,
    pub vis: Visibility,
    /// The span of the `pub` or `local` keyword, if written.
    pub vis_span: Option<Range<usize>>,
    pub pattern: Pattern,
    pub ty: Option<TypeExpr>,
    pub value: Expr,
    pub span: Range<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: Ident,
    pub ty: Option<TypeExpr>,
    pub id: NodeId,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TypeExpr {
    pub kind: TypeKind,
    pub span: Range<usize>,
}

/// The types M1 can write in annotations: the primitives, `()`, function types, tuples and records.
#[derive(Debug, Clone, PartialEq)]
pub enum TypeKind {
    /// A type with a syntax error (ADR 0087).
    Error,
    Int,
    Float,
    /// `Length`: pixels (M2).
    Length,
    /// `Duration`: milliseconds (M2).
    Duration,
    /// `Color`: RGBA (M2).
    Color,
    /// `Vec2`, `Vec3` or `Vec4`: a vector of 2, 3 or 4 `float` components (ADR 0084). The number is the component
    /// count.
    Vec(u8),
    /// `Regex`: a compiled regular expression, from `std/re` (M2 ticket #23).
    Regex,
    /// `Bytes`: an opaque payload of any bytes, made by services only (#262, part A). No constraint holds for it.
    Bytes,
    /// `Time`: UTC milliseconds since the epoch, from `std/time` (M2 ticket #24).
    Time,
    /// `Element`: the value of an element expression (SPEC 10.1).
    Element,
    Bool,
    String,
    Unit,
    /// `fn(T, ...) -> T`
    Fn(Vec<TypeExpr>, Box<TypeExpr>),
    /// `(T, U, ...)`. One element is a 1-tuple, which sema reports (E0108).
    Tuple(Vec<TypeExpr>),
    /// `{x: T, y: U | r}`: fields in source order, and the optional row variable (`| r`), which makes the
    /// record open: it has at least these fields (SPEC 6.3).
    Record {
        fields: Vec<TypeField>,
        row: Option<Ident>,
    },
    /// `[T]`: an array of `T` (M1 ticket #11).
    Array(Box<TypeExpr>),
    /// A type parameter of the enclosing enum declaration: a lower-case name.
    Var(String),
    /// An enum type, `Option[int]`, `shapes.Shape`: an optional package qualifier, the name and the type
    /// arguments (none if the enum has no parameters).
    Named {
        qual: Option<Ident>,
        name: Ident,
        args: Vec<TypeExpr>,
    },
}

/// One field of a record type: `name: type`.
#[derive(Debug, Clone, PartialEq)]
pub struct TypeField {
    pub name: Ident,
    pub ty: TypeExpr,
}

/// A field of a record literal, record update or record pattern before its value is known: `name = value`,
/// or `name` alone, which is `name = name`.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldInit {
    pub name: Ident,
    pub value: Expr,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Pattern {
    /// Where the parser found no pattern after a syntax error (ADR 0087). It binds nothing and can match anything.
    Error { span: Range<usize> },
    /// `_`
    Wild { span: Range<usize> },
    /// A name that binds the value.
    Bind { name: Ident, id: NodeId },
    /// `(p, q, ...)`. One item is a 1-tuple, which sema reports (E0108).
    Tuple { items: Vec<Pattern>, span: Range<usize> },
    /// `{x, y = p}`: matches any record that has these fields (SPEC 4).
    Record { fields: Vec<FieldPattern>, span: Range<usize> },
    /// A literal: an integer, string or bool value.
    Lit { value: LitValue, span: Range<usize> },
    /// An enum variant, optionally qualified (`Option.Some(x)`, `shapes.Circle(r)`), with positional
    /// sub-patterns (none for a variant without payload). `id` is the node of the pattern: sema records
    /// which variant it resolved to there.
    Variant { qual: Option<Ident>, name: Ident, args: Vec<Pattern>, id: NodeId, span: Range<usize> },
}

/// The value of a literal pattern.
#[derive(Debug, Clone, PartialEq)]
pub enum LitValue {
    Int(i64),
    Str(String),
    Bool(bool),
}

/// One field of a record pattern: the label and the pattern its value must match (`{x}` binds `x`).
#[derive(Debug, Clone, PartialEq)]
pub struct FieldPattern {
    pub name: Ident,
    pub pattern: Pattern,
}

impl Pattern {
    /// The source range of the pattern.
    pub fn span(&self) -> Range<usize> {
        match self {
            Pattern::Error { span }
            | Pattern::Wild { span }
            | Pattern::Tuple { span, .. }
            | Pattern::Record { span, .. }
            | Pattern::Lit { span, .. }
            | Pattern::Variant { span, .. } => span.clone(),
            Pattern::Bind { name, .. } => name.span.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub id: NodeId,
    pub stmts: Vec<Stmt>,
    /// From the first statement to the end of the last one; empty blocks have an empty span.
    pub span: Range<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    /// `let pattern [: type] = value`; `span` starts at the `let` keyword.
    Let {
        pattern: Pattern,
        ty: Option<TypeExpr>,
        value: Expr,
        span: Range<usize>,
    },
    /// `state name [: type] = value` or `derived name [: type] = value`, directly in a component body (SPEC 10.2).
    /// `id` is the binding's node; sema reports the other places (E0325).
    Reactive {
        kind: ReactiveKind,
        name: Ident,
        id: NodeId,
        ty: Option<TypeExpr>,
        value: Expr,
        span: Range<usize>,
    },
    /// `var name [: type] = value`, only in function bodies. `id` is the binding's node.
    Var {
        name: Ident,
        id: NodeId,
        ty: Option<TypeExpr>,
        value: Expr,
        span: Range<usize>,
    },
    /// `target = value` or `target op= value`. The target is a place (SPEC 4): a name, or a chain of fields
    /// and indexes below a name. Its root must be a `var` (E0203).
    Assign {
        target: Expr,
        op: AssignOp,
        op_span: Range<usize>,
        value: Expr,
        span: Range<usize>,
    },
    Return {
        value: Option<Expr>,
        span: Range<usize>,
    },
    Break {
        span: Range<usize>,
    },
    Continue {
        span: Range<usize>,
    },
    Expr(Expr),
}

/// The keyword of a reactive declaration: `state` is a cell written by handlers, `derived` a memo (SPEC 10.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReactiveKind {
    State,
    Derived,
}

impl ReactiveKind {
    pub fn keyword(self) -> &'static str {
        match self {
            ReactiveKind::State => "state",
            ReactiveKind::Derived => "derived",
        }
    }
}

impl LetItem {
    /// The keyword of the declaration: `let`, `state` or `derived`.
    pub fn keyword(&self) -> &'static str {
        self.reactive.map_or("let", ReactiveKind::keyword)
    }
}

/// The operator of an assignment: `=`, or a compound operator with the binary operator it applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignOp {
    Set,
    Compound(BinOp),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub id: NodeId,
    pub span: Range<usize>,
    pub kind: ExprKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    /// Where the parser could not go on after a syntax error (ADR 0087), with the expressions that it did read. Its type
    /// is not known, and a program with one does not run.
    Error(Vec<Expr>),
    Int(i64),
    Float(f64),
    /// `8px`: a `Length` in pixels (M2).
    Length(f64),
    /// `200ms`: a `Duration` in milliseconds (M2).
    Duration(i64),
    /// `#rrggbb`: a `Color` as RGBA bytes (M2).
    Color([u8; 4]),
    /// A string literal: its pieces in order, text with escapes decoded, and interpolated expressions.
    Str(Vec<StrPart>),
    Bool(bool),
    /// `()`
    Unit,
    /// `(a, b, ...)`. One item is a 1-tuple (the trailing comma `(a,)`), which sema reports (E0108).
    Tuple(Vec<Expr>),
    /// `{x = a, y}`: a record literal, fields in source order.
    Record(Vec<FieldInit>),
    /// `{base with x = a, ...}`: a copy of `base` with the given fields replaced (SPEC 6.3).
    RecordUpdate {
        base: Box<Expr>,
        fields: Vec<FieldInit>,
    },
    Name(String),
    /// `[a, b, ...]`: an array literal. `[]` is the empty array.
    Array(Vec<Expr>),
    /// `base[index]`: the element of an array at a 0-based index (E0503 when out of bounds).
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
    },
    /// `base.name`: qualified access to an item of an imported package.
    Member {
        base: Box<Expr>,
        name: Ident,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    /// `try e`: the payload of an `Option` or `Result` value, or an early return of its `None` or `Err` from the
    /// enclosing function (SPEC 7). The keyword span is `op_span`.
    Try {
        op_span: Range<usize>,
        operand: Box<Expr>,
    },
    Unary {
        op: UnOp,
        op_span: Range<usize>,
        operand: Box<Expr>,
    },
    Binary {
        op: BinOp,
        op_span: Range<usize>,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    /// `value ~ motion` (M6, ADR 0077): a property that glides.
    Motion {
        value: Box<Expr>,
        motion: Box<Expr>,
    },
    /// `if` with its `elseif` chain. An `elseif` is a nested `If` whose `kw_span` is the `elseif`
    /// keyword. `els` is an `If` (for `elseif`) or a `Block` expression (for `else`).
    If {
        kw_span: Range<usize>,
        cond: Box<Expr>,
        then: Block,
        els: Option<Box<Expr>>,
    },
    /// `while cond do body end`; its type is `()`.
    While {
        cond: Box<Expr>,
        body: Block,
    },
    /// `for pattern in iter do body end`; its type is `()`. The pattern is irrefutable (as for `let`).
    For {
        pattern: Pattern,
        iter: Box<Expr>,
        body: Block,
    },
    /// `do ... end`
    Block(Block),
    /// `match scrutinee arm+ end` (SPEC 4). Its type is the common type of the arm bodies.
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<Arm>,
    },
    /// `fn(params) [: type] body end`, a function value. Its body can use the names around it.
    Lambda {
        params: Vec<Param>,
        ret: Option<TypeExpr>,
        body: Block,
    },
    /// `[pkg.]Name { entries }`: an element (SPEC 10.1), of type `Element`. The name is a built-in element, a component
    /// of the package, or with `pkg` a `pub` component of the imported package `pkg`.
    Element {
        qual: Option<Ident>,
        name: Ident,
        entries: Vec<ElementEntry>,
    },
}

/// One entry of an element (SPEC 10.1). `name = value` is a property. A bare name is a property `name = name` if the
/// element has a prop of that name, else a child: the name is an expression of type `Element` (sema decides). Any
/// other expression is a child.
#[derive(Debug, Clone, PartialEq)]
pub enum ElementEntry {
    Prop(FieldInit),
    Bare(Expr),
    Child(Expr),
    /// `if c then entries (elseif c then entries)* [else entries] end` (SPEC 4): the entries of the first branch whose
    /// condition holds, none if no branch does.
    If {
        branches: Vec<(Expr, Vec<ElementEntry>)>,
        otherwise: Option<Vec<ElementEntry>>,
    },
    /// `for pattern in iter key key do entries end` (SPEC 4): the entries for each item of `iter`. `key` gives each
    /// item an identity that must differ from the others.
    For {
        pattern: Pattern,
        iter: Box<Expr>,
        key: Box<Expr>,
        body: Vec<ElementEntry>,
    },
    /// `match scrutinee (pattern [if guard] => entry)+ end` (SPEC 4): the entry of the first arm that matches.
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<ElementArm>,
    },
}

/// One arm of a `match` in an element: `pattern [if guard] => entry`. Its body is one entry, which is never a property.
#[derive(Debug, Clone, PartialEq)]
pub struct ElementArm {
    pub pattern: Pattern,
    pub guard: Option<Expr>,
    pub body: ElementEntry,
}

/// One arm of a `match`: `pattern [if guard] => body`. The arm's bindings are in scope in the guard and the body.
#[derive(Debug, Clone, PartialEq)]
pub struct Arm {
    pub pattern: Pattern,
    pub guard: Option<Expr>,
    pub body: Expr,
    pub span: Range<usize>,
}

/// One piece of a string literal: text, or an interpolated `{expr}`.
#[derive(Debug, Clone, PartialEq)]
pub enum StrPart {
    Text(String),
    Expr(Expr),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BinOp {
    Concat,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}
