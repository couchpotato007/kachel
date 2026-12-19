//! The abstract syntax tree of one source file. Spans are byte ranges. Every expression, block and
//! binding has a `NodeId`; the ids of one file are dense (`0..node_count`), so later passes can keep
//! their per-node data in vectors.

use std::ops::Range;

/// Identifies an expression, block or binding within one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u32);

#[derive(Debug, Clone, PartialEq)]
pub struct File {
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Fn(FnItem),
    Let(LetItem),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Ident {
    pub name: String,
    pub span: Range<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FnItem {
    pub public: bool,
    pub name: Ident,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    pub body: Block,
    pub span: Range<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LetItem {
    pub public: bool,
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

/// The types M1 can write in annotations: the primitives, `()`, and function types.
#[derive(Debug, Clone, PartialEq)]
pub enum TypeKind {
    Int,
    Float,
    Bool,
    String,
    Unit,
    /// `fn(T, ...) -> T`
    Fn(Vec<TypeExpr>, Box<TypeExpr>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Pattern {
    /// `_`
    Wild { span: Range<usize> },
    /// A name that binds the value.
    Bind { name: Ident, id: NodeId },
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
    /// `var name [: type] = value`, only in function bodies. `id` is the binding's node.
    Var {
        name: Ident,
        id: NodeId,
        ty: Option<TypeExpr>,
        value: Expr,
        span: Range<usize>,
    },
    /// `name = value` or `name op= value`. `id` is the node of the name in the target position.
    Assign {
        name: Ident,
        id: NodeId,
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
    Int(i64),
    Float(f64),
    /// A string literal: its pieces in order, text with escapes decoded, and interpolated expressions.
    Str(Vec<StrPart>),
    Bool(bool),
    /// `()`
    Unit,
    Name(String),
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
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
    /// `do ... end`
    Block(Block),
    /// `fn(params) [: type] body end`, a function value. Its body can use the names around it.
    Lambda {
        params: Vec<Param>,
        ret: Option<TypeExpr>,
        body: Block,
    },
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
