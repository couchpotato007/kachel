//! The checker: resolves names and infers types for one file. Top-level items are inferred per
//! strongly connected component of their reference graph, in dependency order, and each component is
//! generalised after it is inferred (SPEC 6.2: levels, value restriction). Every binding of a type
//! variable records where it came from, so that a mismatch can point back to its cause.

use crate::types::Ty;
use crate::{diagnostic, Builtin, Model, Res};
use kachel_diag::{span_of, Diagnostic, Edit, Fix};
use kachel_syntax::ast::*;
use std::collections::HashMap;
use std::ops::Range;

/// Where a unification happened: the offending expression, optionally the origin of the expected type
/// with a short description (a label, e.g. "this annotation"), and what the found side is.
#[derive(Clone)]
struct Reason {
    span: Range<usize>,
    origin: Option<(Range<usize>, &'static str)>,
    /// What the found side is, for origin records: "this argument", "this literal", ...
    desc: &'static str,
}

/// A local binding: a parameter, a `let` or a `var`.
#[derive(Debug, Clone)]
struct Local {
    name: String,
    id: NodeId,
    ty: Ty,
    /// The generalised type of a `let` whose value is a syntactic value (SPEC 6.2).
    scheme: Option<Scheme>,
    /// Only a `var` can be assigned to.
    mutable: bool,
    /// The `let` keyword of a `let` binding (for the label and fix of E0203).
    let_kw: Option<Range<usize>>,
    /// The name where the binding is declared (for labels).
    decl: Range<usize>,
}

/// A constraint on a type variable (SPEC 6.5). The set is closed; only `num` exists so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Constraint {
    Num,
}

impl Constraint {
    /// Whether the concrete type `t` satisfies the constraint.
    fn holds(self, t: &Ty) -> bool {
        match self {
            Constraint::Num => matches!(t, Ty::Int | Ty::Float),
        }
    }

    fn text(self) -> &'static str {
        match self {
            Constraint::Num => "num",
        }
    }
}

/// A constraint a type variable carries, with the operator that asked for it (for the message).
#[derive(Debug, Clone)]
struct Need {
    constraint: Constraint,
    op: &'static str,
    op_span: Range<usize>,
    /// Whether the constraint was copied from a scheme at an instantiation (not written at this use).
    from_scheme: bool,
}

/// A type scheme: the quantified variables with their constraints, and the type that mentions them.
/// Instantiation copies the variables (and their constraints) at each use.
#[derive(Debug, Clone)]
struct Scheme {
    vars: Vec<(u32, Vec<Need>)>,
    ty: Ty,
}

/// Why a unification failed.
enum Clash {
    /// The two types clash; the pair is the innermost pair of types that do not match.
    Mismatch(Ty, Ty),
    /// A variable would contain itself.
    Infinite(u32, Ty),
    /// A constraint of a variable is not satisfied by the concrete type.
    Unsatisfied(Need, Ty),
}

/// The check that an operand of a comparison has to pass once all types are known.
#[derive(Clone, Copy)]
enum Compare {
    Eq,
    Ord,
}

fn ty_of(t: &TypeExpr) -> Ty {
    match &t.kind {
        TypeKind::Int => Ty::Int,
        TypeKind::Float => Ty::Float,
        TypeKind::Bool => Ty::Bool,
        TypeKind::String => Ty::Str,
        TypeKind::Unit => Ty::Unit,
        TypeKind::Fn(params, ret) => Ty::Fn(params.iter().map(ty_of).collect(), Box::new(ty_of(ret))),
    }
}

/// A syntactic value (SPEC 6.2): the only right-hand sides a `let` is generalised for. Lambdas and
/// literals; constructors and records do not exist yet.
fn is_value(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Lambda { .. } | ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Unit => true,
        ExprKind::Str(parts) => parts.iter().all(|p| matches!(p, StrPart::Text(_))),
        _ => false,
    }
}

/// The description of a value in origin records ("this literal", "this function", ...).
fn value_desc(e: &Expr) -> &'static str {
    match &e.kind {
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_) => "this literal",
        ExprKind::Lambda { .. } => "this function",
        _ => "this value",
    }
}

fn name_span(item: &Item) -> Range<usize> {
    match item {
        Item::Fn(f) => f.name.span.clone(),
        Item::Let(l) => match &l.pattern {
            Pattern::Bind { name, .. } => name.span.clone(),
            Pattern::Wild { span } => span.clone(),
        },
    }
}

/// The text of a compound assignment operator, for messages.
fn compound_text(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "+=",
        BinOp::Sub => "-=",
        BinOp::Mul => "*=",
        BinOp::Div => "/=",
        BinOp::Rem => "%=",
        _ => unreachable!("only arithmetic operators have a compound form"),
    }
}

/// The name of a top-level `let` (`_` for a pattern that binds nothing).
fn let_name(item: &Item) -> String {
    match item {
        Item::Let(LetItem {
            pattern: Pattern::Bind { name, .. },
            ..
        }) => name.name.clone(),
        _ => "_".to_string(),
    }
}

/// The state of a top-level let in the initialisation order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Visit {
    New,
    OnPath,
    Done,
}

fn op_text(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "+",
        BinOp::Sub => "-",
        BinOp::Mul => "*",
        BinOp::Div => "/",
        BinOp::Rem => "%",
        _ => unreachable!("only arithmetic operators need a constraint"),
    }
}

/// The name of the n-th type variable in a message: a, b, ..., z, aa, ab, ...
fn letter_name(index: usize) -> String {
    let mut i = index;
    let mut name = String::new();
    loop {
        name.insert(0, (b'a' + (i % 26) as u8) as char);
        if i < 26 {
            break;
        }
        i = i / 26 - 1;
    }
    name
}

/// Whether a function item is the entry point: `pub fn main()` with no parameters.
fn is_main(f: &FnItem) -> bool {
    f.public && f.name.name == "main" && f.params.is_empty()
}

pub(crate) fn check_file(path: &str, text: &str, file: &File, node_count: usize) -> (Vec<Diagnostic>, Model) {
    let mut c = Checker {
        path,
        text,
        items: &file.items,
        types: vec![None; node_count],
        res: vec![None; node_count],
        subst: Vec::new(),
        levels: Vec::new(),
        origin: Vec::new(),
        cons: Vec::new(),
        level: 0,
        diags: Vec::new(),
        top: HashMap::new(),
        item_tys: vec![Ty::Unit; file.items.len()],
        item_schemes: vec![None; file.items.len()],
        param_spans: Vec::new(),
        scopes: Vec::new(),
        frame_base: 0,
        ret: None,
        refs: vec![Vec::new(); file.items.len()],
        operands: Vec::new(),
        int_lits: Vec::new(),
    };
    c.collect_items();
    c.refs = c.item_refs();
    for scc in strongly_connected(&c.refs) {
        c.check_scc(&scc);
    }
    c.check_operands();
    let init_order = c.order_inits();
    let types = c
        .types
        .iter()
        .map(|t| t.as_ref().map_or(Ty::Unit, |t| c.zonk(t)))
        .collect();
    let model = Model {
        types,
        res: c.res.clone(),
        init_order,
    };
    (c.diags, model)
}

/// Tarjan's algorithm. The components come out with every component before the ones that use it,
/// so a component can be inferred once the components it refers to are. Each component is sorted.
fn strongly_connected(graph: &[Vec<usize>]) -> Vec<Vec<usize>> {
    const UNVISITED: usize = usize::MAX;
    struct Tarjan<'g> {
        graph: &'g [Vec<usize>],
        index: Vec<usize>,
        low: Vec<usize>,
        on_stack: Vec<bool>,
        stack: Vec<usize>,
        next: usize,
        out: Vec<Vec<usize>>,
    }
    fn visit(v: usize, t: &mut Tarjan) {
        t.index[v] = t.next;
        t.low[v] = t.next;
        t.next += 1;
        t.stack.push(v);
        t.on_stack[v] = true;
        let graph = t.graph;
        for &w in &graph[v] {
            if t.index[w] == UNVISITED {
                visit(w, t);
                t.low[v] = t.low[v].min(t.low[w]);
            } else if t.on_stack[w] {
                t.low[v] = t.low[v].min(t.index[w]);
            }
        }
        if t.low[v] == t.index[v] {
            let mut component = Vec::new();
            loop {
                let w = t.stack.pop().expect("v is on the stack");
                t.on_stack[w] = false;
                component.push(w);
                if w == v {
                    break;
                }
            }
            component.sort_unstable();
            t.out.push(component);
        }
    }
    let n = graph.len();
    let mut t = Tarjan {
        graph,
        index: vec![UNVISITED; n],
        low: vec![0; n],
        on_stack: vec![false; n],
        stack: Vec::new(),
        next: 0,
        out: Vec::new(),
    };
    for v in 0..n {
        if t.index[v] == UNVISITED {
            visit(v, &mut t);
        }
    }
    t.out
}

/// Finds the top-level items a body refers to, skipping names that a local binding shadows.
struct RefFinder<'a> {
    top: &'a HashMap<String, usize>,
    scopes: Vec<Vec<String>>,
    found: Vec<usize>,
}

impl RefFinder<'_> {
    fn is_local(&self, name: &str) -> bool {
        self.scopes.iter().any(|s| s.iter().any(|n| n == name))
    }

    fn name(&mut self, name: &str) {
        if !self.is_local(name) {
            if let Some(&i) = self.top.get(name) {
                self.found.push(i);
            }
        }
    }

    fn bind(&mut self, name: &str) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.push(name.to_string());
        }
    }

    fn block(&mut self, b: &Block) {
        self.scopes.push(Vec::new());
        for s in &b.stmts {
            self.stmt(s);
        }
        self.scopes.pop();
    }

    fn stmt(&mut self, s: &Stmt) {
        match s {
            Stmt::Let { pattern, value, .. } => {
                self.expr(value);
                if let Pattern::Bind { name, .. } = pattern {
                    self.bind(&name.name);
                }
            }
            Stmt::Var { name, value, .. } => {
                self.expr(value);
                self.bind(&name.name);
            }
            Stmt::Assign { name, value, .. } => {
                self.name(&name.name);
                self.expr(value);
            }
            Stmt::Return { value, .. } => {
                if let Some(v) = value {
                    self.expr(v);
                }
            }
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
            Stmt::Expr(e) => self.expr(e),
        }
    }

    fn expr(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Unit => {}
            ExprKind::Str(parts) => {
                for part in parts {
                    if let StrPart::Expr(x) = part {
                        self.expr(x);
                    }
                }
            }
            ExprKind::Name(n) => self.name(n),
            ExprKind::Call { callee, args } => {
                self.expr(callee);
                for a in args {
                    self.expr(a);
                }
            }
            ExprKind::Unary { operand, .. } => self.expr(operand),
            ExprKind::Binary { lhs, rhs, .. } => {
                self.expr(lhs);
                self.expr(rhs);
            }
            ExprKind::If { cond, then, els, .. } => {
                self.expr(cond);
                self.block(then);
                if let Some(x) = els {
                    self.expr(x);
                }
            }
            ExprKind::While { cond, body } => {
                self.expr(cond);
                self.block(body);
            }
            ExprKind::Block(b) => self.block(b),
            ExprKind::Lambda { params, body, .. } => {
                self.scopes.push(params.iter().map(|p| p.name.name.clone()).collect());
                self.block(body);
                self.scopes.pop();
            }
        }
    }
}

struct Checker<'a> {
    path: &'a str,
    text: &'a str,
    items: &'a [Item],
    /// Type of each expression or block, by node id (before zonking).
    types: Vec<Option<Ty>>,
    res: Vec<Option<Res>>,
    /// Union-find style substitution: `subst[v]` is the binding of variable `v`.
    subst: Vec<Option<Ty>>,
    /// The level of each variable: the let-nesting depth it was created at (SPEC 6.2). Only
    /// variables above the level of a `let` are generalised by it.
    levels: Vec<u32>,
    /// Where each bound variable got its binding: the span and a short text, for origin chains.
    origin: Vec<Option<(Range<usize>, String)>>,
    /// The constraints of each variable. Only roots (unbound variables) carry them.
    cons: Vec<Vec<Need>>,
    /// The current level.
    level: u32,
    diags: Vec<Diagnostic>,
    /// Top-level names to item index.
    top: HashMap<String, usize>,
    /// Per item: the monomorphic type while its component is inferred (a function type, or the type
    /// of a top-level `let`).
    item_tys: Vec<Ty>,
    /// Per item: the scheme once the item's component is generalised.
    item_schemes: Vec<Option<Scheme>>,
    /// Per item: the spans of the parameter names of a function (empty for lets).
    param_spans: Vec<Vec<Range<usize>>>,
    /// Local scopes, innermost last.
    scopes: Vec<Vec<Local>>,
    /// The index of the first scope of the current function or lambda. Locals in earlier scopes are captures.
    frame_base: usize,
    /// The return type of the function being checked, with the span of its annotation if any.
    ret: Option<(Ty, Option<Range<usize>>)>,
    /// Per top-level item: the top-level items it refers to (by its body or value).
    refs: Vec<Vec<usize>>,
    /// Operands of comparisons, checked once all types are known.
    operands: Vec<(Range<usize>, Ty, Compare)>,
    /// The spans of all integer literals, so that a mismatch can offer `1.0` as a fix.
    int_lits: Vec<Range<usize>>,
}

impl<'a> Checker<'a> {
    // ----- items --------------------------------------------------------------------------------

    fn collect_items(&mut self) {
        let items = self.items;
        for (i, item) in items.iter().enumerate() {
            match item {
                Item::Fn(f) => {
                    self.param_spans.push(f.params.iter().map(|p| p.name.span.clone()).collect());
                    self.declare(i, &f.name);
                }
                Item::Let(l) => {
                    self.param_spans.push(Vec::new());
                    if let Pattern::Bind { name, .. } = &l.pattern {
                        self.declare(i, name);
                    }
                }
            }
        }
    }

    fn declare(&mut self, index: usize, name: &Ident) {
        if let Some(&first) = self.top.get(&name.name) {
            let first_span = name_span(&self.items[first]);
            self.error(
                "E0202",
                format!("`{}` is already defined", name.name),
                name.span.clone(),
                vec![(first_span, "first defined here".into())],
            );
        } else {
            self.top.insert(name.name.clone(), index);
        }
    }

    /// The reference graph of the top-level items: for each item, the items its body or value uses.
    fn item_refs(&self) -> Vec<Vec<usize>> {
        self.items
            .iter()
            .map(|item| {
                let mut finder = RefFinder {
                    top: &self.top,
                    scopes: Vec::new(),
                    found: Vec::new(),
                };
                match item {
                    Item::Fn(f) => {
                        finder.scopes.push(f.params.iter().map(|p| p.name.name.clone()).collect());
                        finder.block(&f.body);
                    }
                    Item::Let(l) => finder.expr(&l.value),
                }
                let mut found = finder.found;
                found.sort_unstable();
                found.dedup();
                found
            })
            .collect()
    }

    /// Infers one strongly connected component of items: declares their monomorphic types, checks
    /// their bodies and values, then generalises them (SPEC 6.2). Inside the component uses are
    /// monomorphic, because the items have no schemes yet.
    fn check_scc(&mut self, component: &[usize]) {
        let items = self.items;
        self.level = 1;
        for &i in component {
            self.item_tys[i] = match &items[i] {
                Item::Fn(f) => {
                    let params = f
                        .params
                        .iter()
                        .map(|p| match &p.ty {
                            Some(t) => ty_of(t),
                            None => self.fresh(),
                        })
                        .collect();
                    let ret = match &f.ret {
                        Some(t) => ty_of(t),
                        None => self.fresh(),
                    };
                    Ty::Fn(params, Box::new(ret))
                }
                Item::Let(l) => match &l.ty {
                    Some(t) => ty_of(t),
                    None => self.fresh(),
                },
            };
        }
        for &i in component {
            match &items[i] {
                Item::Fn(f) => {
                    let before = self.subst.len();
                    self.check_fn(i, f);
                    if is_main(f) {
                        self.default_nums_from(before);
                    }
                }
                Item::Let(l) => self.check_let(i, l),
            }
        }
        self.level = 0;
        for &i in component {
            let ty = self.item_tys[i].clone();
            let generalise = match &items[i] {
                Item::Fn(_) => true,
                Item::Let(l) => is_value(&l.value),
            };
            if generalise {
                self.item_schemes[i] = Some(self.generalize(&ty));
            } else {
                self.demote(&ty);
            }
        }
    }

    fn check_fn(&mut self, index: usize, f: &FnItem) {
        let (params, ret) = match &self.item_tys[index] {
            Ty::Fn(params, ret) => (params.clone(), (**ret).clone()),
            other => unreachable!("a function item has a function type, found {other}"),
        };
        let bindings = f
            .params
            .iter()
            .zip(params)
            .map(|(p, t)| Local {
                name: p.name.name.clone(),
                id: p.id,
                ty: t,
                scheme: None,
                mutable: false,
                let_kw: None,
                decl: p.name.span.clone(),
            })
            .collect();
        self.scopes = vec![bindings];
        let origin = f.ret.as_ref().map(|t| t.span.clone());
        self.ret = Some((ret.clone(), origin.clone()));
        let body = self.block(&f.body);
        let body_reason = Reason {
            span: f.body.span.clone(),
            origin: origin.map(|o| (o, "this return type")),
            desc: "this body",
        };
        self.unify(&ret, &body, &body_reason);
        self.scopes.clear();
        self.ret = None;
    }

    fn check_let(&mut self, index: usize, l: &LetItem) {
        self.scopes.clear();
        let value = self.expr(&l.value);
        let declared = self.item_tys[index].clone();
        let origin = l.ty.as_ref().map(|t| (t.span.clone(), "this annotation"));
        self.unify(
            &declared,
            &value,
            &Reason {
                span: l.value.span.clone(),
                origin,
                desc: value_desc(&l.value),
            },
        );
    }

    // ----- blocks and statements ----------------------------------------------------------------

    fn block(&mut self, b: &Block) -> Ty {
        self.scopes.push(Vec::new());
        let mut result = Ty::Unit;
        for s in &b.stmts {
            result = match s {
                Stmt::Let {
                    pattern,
                    ty,
                    value,
                    span,
                } => {
                    // The value is one level deeper: its variables are generalised below if it is a value.
                    self.level += 1;
                    let vt = self.expr(value);
                    self.level -= 1;
                    let bound = match ty {
                        Some(t) => {
                            let at = ty_of(t);
                            let origin = Some((t.span.clone(), "this annotation"));
                            self.unify(
                                &at,
                                &vt,
                                &Reason {
                                    span: value.span.clone(),
                                    origin,
                                    desc: value_desc(value),
                                },
                            );
                            at
                        }
                        None => vt,
                    };
                    match pattern {
                        Pattern::Bind { name, id } => {
                            let scheme = if is_value(value) {
                                Some(self.generalize(&bound))
                            } else {
                                self.demote(&bound);
                                None
                            };
                            let local = Local {
                                name: name.name.clone(),
                                id: *id,
                                ty: bound,
                                scheme,
                                mutable: false,
                                let_kw: Some(span.start..span.start + "let".len()),
                                decl: name.span.clone(),
                            };
                            self.declare_local(local);
                        }
                        Pattern::Wild { .. } => self.demote(&bound),
                    }
                    Ty::Unit
                }
                Stmt::Var { name, id, ty, value, .. } => {
                    let vt = self.expr(value);
                    let bound = match ty {
                        Some(t) => {
                            let at = ty_of(t);
                            let origin = Some((t.span.clone(), "this annotation"));
                            self.unify(
                                &at,
                                &vt,
                                &Reason {
                                    span: value.span.clone(),
                                    origin,
                                    desc: value_desc(value),
                                },
                            );
                            at
                        }
                        None => vt,
                    };
                    // A `var` is never generalised.
                    self.demote(&bound);
                    let local = Local {
                        name: name.name.clone(),
                        id: *id,
                        ty: bound,
                        scheme: None,
                        mutable: true,
                        let_kw: None,
                        decl: name.span.clone(),
                    };
                    self.declare_local(local);
                    Ty::Unit
                }
                Stmt::Assign {
                    name,
                    id,
                    op,
                    op_span,
                    value,
                    ..
                } => {
                    self.assign(name, *id, *op, op_span, value);
                    Ty::Unit
                }
                Stmt::Break { .. } | Stmt::Continue { .. } => {
                    // Like `return`: a jump diverges, so the block fits any type.
                    self.fresh()
                }
                Stmt::Return { value, span } => {
                    let vt = match value {
                        Some(v) => self.expr(v),
                        None => Ty::Unit,
                    };
                    let at = value.as_ref().map_or(span.clone(), |v| v.span.clone());
                    let desc = value.as_ref().map_or("this return", value_desc);
                    if let Some((ret, origin)) = self.ret.clone() {
                        self.unify(
                            &ret,
                            &vt,
                            &Reason {
                                span: at,
                                origin: origin.map(|o| (o, "this return type")),
                                desc,
                            },
                        );
                    }
                    // A block that ends in `return` diverges, so it fits any type.
                    self.fresh()
                }
                Stmt::Expr(e) => self.expr(e),
            };
        }
        self.scopes.pop();
        self.types[b.id.0 as usize] = Some(result.clone());
        result
    }

    // ----- expressions --------------------------------------------------------------------------

    fn expr(&mut self, e: &Expr) -> Ty {
        let ty = match &e.kind {
            ExprKind::Int(_) => {
                self.int_lits.push(e.span.clone());
                Ty::Int
            }
            ExprKind::Float(_) => Ty::Float,
            ExprKind::Str(parts) => {
                // An interpolated value can have any type: every type has `show`.
                for part in parts {
                    if let StrPart::Expr(x) = part {
                        self.expr(x);
                    }
                }
                Ty::Str
            }
            ExprKind::Bool(_) => Ty::Bool,
            ExprKind::Unit => Ty::Unit,
            ExprKind::Name(name) => self.name(e, name),
            ExprKind::Call { callee, args } => self.call(e, callee, args),
            ExprKind::Unary { op, op_span, operand } => {
                let t = self.expr(operand);
                match op {
                    UnOp::Neg => {
                        let a = self.fresh_need(Need {
                            constraint: Constraint::Num,
                            from_scheme: false,
                            op: "-",
                            op_span: op_span.clone(),
                        });
                        self.unify(
                            &a,
                            &t,
                            &Reason {
                                span: operand.span.clone(),
                                origin: Some((op_span.clone(), "this operator")),
                                desc: "this operand",
                            },
                        );
                        a
                    }
                    UnOp::Not => {
                        self.unify(
                            &Ty::Bool,
                            &t,
                            &Reason {
                                span: operand.span.clone(),
                                origin: Some((op_span.clone(), "this operator")),
                                desc: "this operand",
                            },
                        );
                        Ty::Bool
                    }
                }
            }
            ExprKind::Binary { op, op_span, lhs, rhs } => self.binary(*op, op_span, lhs, rhs),
            ExprKind::If { kw_span, cond, then, els } => {
                self.if_expr(kw_span, cond, then, els.as_deref())
            }
            ExprKind::Block(b) => self.block(b),
            ExprKind::Lambda { params, ret, body } => self.lambda(params, ret.as_ref(), body),
            ExprKind::While { cond, body } => {
                let ct = self.expr(cond);
                self.unify(
                    &Ty::Bool,
                    &ct,
                    &Reason {
                        span: cond.span.clone(),
                        origin: None,
                        desc: "this condition",
                    },
                );
                // The body's value is discarded, so it can have any type.
                self.block(body);
                Ty::Unit
            }
        };
        self.types[e.id.0 as usize] = Some(ty.clone());
        ty
    }

    /// `fn(params) [: type] body end`: the parameters are fresh (or annotated) and the body sees the
    /// names around the lambda, which it captures by value (SPEC 7).
    fn lambda(&mut self, params: &[Param], ret: Option<&TypeExpr>, body: &Block) -> Ty {
        let ptys: Vec<Ty> = params
            .iter()
            .map(|p| match &p.ty {
                Some(t) => ty_of(t),
                None => self.fresh(),
            })
            .collect();
        let rty = match ret {
            Some(t) => ty_of(t),
            None => self.fresh(),
        };
        let locals = params
            .iter()
            .zip(&ptys)
            .map(|(p, t)| Local {
                name: p.name.name.clone(),
                id: p.id,
                ty: t.clone(),
                scheme: None,
                mutable: false,
                let_kw: None,
                decl: p.name.span.clone(),
            })
            .collect();
        let saved_base = std::mem::replace(&mut self.frame_base, self.scopes.len());
        self.scopes.push(locals);
        let saved = self.ret.replace((rty.clone(), ret.map(|t| t.span.clone())));
        let bt = self.block(body);
        let body_reason = Reason {
            span: body.span.clone(),
            origin: ret.map(|t| (t.span.clone(), "this return type")),
            desc: "this body",
        };
        self.unify(&rty, &bt, &body_reason);
        self.ret = saved;
        self.frame_base = saved_base;
        self.scopes.pop();
        Ty::Fn(ptys, Box::new(rty))
    }

    fn declare_local(&mut self, local: Local) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.push(local);
        }
    }

    /// Whether the innermost binding of `name` lies outside the current function or lambda.
    fn is_captured(&self, name: &str) -> bool {
        for (i, scope) in self.scopes.iter().enumerate().rev() {
            if scope.iter().any(|l| l.name == name) {
                return i < self.frame_base;
            }
        }
        false
    }

    fn lookup_local(&self, name: &str) -> Option<Local> {
        for scope in self.scopes.iter().rev() {
            if let Some(local) = scope.iter().rev().find(|l| l.name == name) {
                return Some(local.clone());
            }
        }
        None
    }

    /// The type of a use of a local: a fresh instance of its scheme, or its type.
    fn local_ty(&mut self, local: &Local) -> Ty {
        match &local.scheme {
            Some(s) => {
                let s = s.clone();
                self.instantiate(&s)
            }
            None => local.ty.clone(),
        }
    }

    /// `target = value` or `target op= value`. Only a `var` can be assigned to (E0203).
    fn assign(&mut self, name: &Ident, id: NodeId, op: AssignOp, op_span: &Range<usize>, value: &Expr) {
        let target_ty = match self.lookup_local(&name.name) {
            Some(local) => {
                self.res[id.0 as usize] = Some(Res::Local(local.id));
                if self.is_captured(&name.name) && local.mutable {
                    self.push(
                        "E0206",
                        format!("cannot assign to `{}`: closures capture by value", name.name),
                        name.span.clone(),
                        vec![
                            (name.span.clone(), "assigned inside a closure".into()),
                            (local.decl.clone(), format!("`{}` is declared with var here", name.name)),
                        ],
                        vec![format!("a closure gets a copy of `{}`; return the new value instead", name.name)],
                        vec![],
                    );
                } else if !local.mutable {
                    let mut labels = vec![(name.span.clone(), format!("`{}` is a parameter", name.name))];
                    let mut fixes = vec![];
                    if let Some(kw) = &local.let_kw {
                        labels = vec![(kw.clone(), format!("`{}` is declared with let here", name.name))];
                        fixes.push(("replace let with var".to_string(), kw.clone(), "var".to_string()));
                    }
                    self.push(
                        "E0203",
                        format!("cannot assign to `{}`, which is not a var", name.name),
                        name.span.clone(),
                        labels,
                        vec![],
                        fixes,
                    );
                }
                self.local_ty(&local)
            }
            None => match self.top.get(&name.name).copied() {
                Some(index) => {
                    // A top-level item is never a var. Its `let` cannot become a `var` (a top-level
                    // `var` is E0106), so there is no fix.
                    self.res[id.0 as usize] = Some(Res::Item(index));
                    let label = match &self.items[index] {
                        Item::Let(l) => (
                            l.span.start..l.span.start + "let".len(),
                            format!("`{}` is declared with let here", name.name),
                        ),
                        Item::Fn(f) => (f.name.span.clone(), format!("`{}` is a function", name.name)),
                    };
                    self.error(
                        "E0203",
                        format!("cannot assign to `{}`, which is not a var", name.name),
                        name.span.clone(),
                        vec![label],
                    );
                    self.item_use(index)
                }
                None => {
                    self.error(
                        "E0201",
                        format!("undefined name `{}`", name.name),
                        name.span.clone(),
                        vec![(name.span.clone(), "not defined in this scope".into())],
                    );
                    self.fresh()
                }
            },
        };
        self.types[id.0 as usize] = Some(target_ty.clone());
        let value_ty = self.expr(value);
        match op {
            AssignOp::Set => self.unify(
                &target_ty,
                &value_ty,
                &Reason {
                    span: value.span.clone(),
                    origin: Some((name.span.clone(), "this variable")),
                    desc: value_desc(value),
                },
            ),
            AssignOp::Compound(bin) => {
                let need = Need {
                    constraint: Constraint::Num,
                    from_scheme: false,
                    op: compound_text(bin),
                    op_span: op_span.clone(),
                };
                self.numeric(need, name.span.clone(), value.span.clone(), &target_ty, &value_ty);
            }
        }
    }

    /// The type of a use of a top-level item: its scheme instance, or its monomorphic type while its
    /// component is being inferred.
    fn item_use(&mut self, index: usize) -> Ty {
        match self.item_schemes[index].clone() {
            Some(s) => self.instantiate(&s),
            None => self.item_tys[index].clone(),
        }
    }

    fn name(&mut self, e: &Expr, name: &str) -> Ty {
        if let Some(local) = self.lookup_local(name) {
            self.res[e.id.0 as usize] = Some(Res::Local(local.id));
            return self.local_ty(&local);
        }
        if let Some(&index) = self.top.get(name) {
            self.res[e.id.0 as usize] = Some(Res::Item(index));
            return self.item_use(index);
        }
        let builtin = [Builtin::Print, Builtin::Show, Builtin::Int, Builtin::Float]
            .into_iter()
            .find(|b| b.name() == name);
        if let Some(b) = builtin {
            self.res[e.id.0 as usize] = Some(Res::Builtin(b));
            return match b {
                Builtin::Print => {
                    let v = self.fresh();
                    Ty::Fn(vec![v], Box::new(Ty::Unit))
                }
                Builtin::Show => {
                    let v = self.fresh();
                    Ty::Fn(vec![v], Box::new(Ty::Str))
                }
                Builtin::Int => Ty::Fn(vec![Ty::Float], Box::new(Ty::Int)),
                Builtin::Float => Ty::Fn(vec![Ty::Int], Box::new(Ty::Float)),
            };
        }
        self.error(
            "E0201",
            format!("undefined name `{name}`"),
            e.span.clone(),
            vec![(e.span.clone(), "not defined in this scope".into())],
        );
        self.fresh()
    }

    fn call(&mut self, e: &Expr, callee: &Expr, args: &[Expr]) -> Ty {
        let callee_ty = self.expr(callee);
        let arg_tys: Vec<Ty> = args.iter().map(|a| self.expr(a)).collect();
        let origins: Option<Vec<Range<usize>>> = match &self.res[callee.id.0 as usize] {
            Some(Res::Item(i)) if matches!(self.items[*i], Item::Fn(_)) => {
                Some(self.param_spans[*i].clone())
            }
            _ => None,
        };
        match self.shallow(&callee_ty) {
            Ty::Fn(params, ret) => {
                if params.len() != args.len() {
                    let n = params.len();
                    let m = args.len();
                    self.error(
                        "E0302",
                        format!(
                            "expected {n} {}, found {m}",
                            if n == 1 { "argument" } else { "arguments" }
                        ),
                        e.span.clone(),
                        vec![],
                    );
                    return *ret;
                }
                for (i, (p, a)) in params.iter().zip(arg_tys.iter()).enumerate() {
                    let origin = origins.as_ref().and_then(|o| o.get(i)).map(|s| (s.clone(), "this parameter"));
                    self.unify(
                        p,
                        a,
                        &Reason {
                            span: args[i].span.clone(),
                            origin,
                            desc: "this argument",
                        },
                    );
                }
                *ret
            }
            Ty::Var(_) => {
                let params: Vec<Ty> = args.iter().map(|_| self.fresh()).collect();
                let ret = self.fresh();
                let shape = Ty::Fn(params.clone(), Box::new(ret.clone()));
                self.unify(
                    &callee_ty,
                    &shape,
                    &Reason {
                        span: callee.span.clone(),
                        origin: None,
                        desc: "this function",
                    },
                );
                for ((p, a), arg) in params.iter().zip(arg_tys.iter()).zip(args) {
                    self.unify(
                        p,
                        a,
                        &Reason {
                            span: arg.span.clone(),
                            origin: None,
                            desc: "this argument",
                        },
                    );
                }
                ret
            }
            other => {
                let shown = self.show(&other);
                self.error(
                    "E0303",
                    format!("called value is not a function, found {shown}"),
                    callee.span.clone(),
                    vec![],
                );
                self.fresh()
            }
        }
    }

    fn binary(&mut self, op: BinOp, op_span: &Range<usize>, lhs: &Expr, rhs: &Expr) -> Ty {
        let lt = self.expr(lhs);
        let rt = self.expr(rhs);
        match op {
            BinOp::Concat => {
                let origin = Some((op_span.clone(), "this operator"));
                self.unify(
                    &Ty::Str,
                    &lt,
                    &Reason {
                        span: lhs.span.clone(),
                        origin: origin.clone(),
                        desc: "this operand",
                    },
                );
                self.unify(
                    &Ty::Str,
                    &rt,
                    &Reason {
                        span: rhs.span.clone(),
                        origin,
                        desc: "this operand",
                    },
                );
                Ty::Str
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                let need = Need {
                    constraint: Constraint::Num,
                    from_scheme: false,
                    op: op_text(op),
                    op_span: op_span.clone(),
                };
                self.numeric(need, lhs.span.clone(), rhs.span.clone(), &lt, &rt)
            }
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::Eq | BinOp::Ne => {
                self.unify(
                    &lt,
                    &rt,
                    &Reason {
                        span: rhs.span.clone(),
                        origin: Some((lhs.span.clone(), "this operand")),
                        desc: "this operand",
                    },
                );
                let kind = if matches!(op, BinOp::Eq | BinOp::Ne) {
                    Compare::Eq
                } else {
                    Compare::Ord
                };
                self.operands.push((lhs.span.clone(), lt, kind));
                Ty::Bool
            }
            BinOp::And | BinOp::Or => {
                let op_origin = Some((op_span.clone(), "this operator"));
                self.unify(
                    &Ty::Bool,
                    &lt,
                    &Reason {
                        span: lhs.span.clone(),
                        origin: op_origin.clone(),
                        desc: "this operand",
                    },
                );
                self.unify(
                    &Ty::Bool,
                    &rt,
                    &Reason {
                        span: rhs.span.clone(),
                        origin: op_origin,
                        desc: "this operand",
                    },
                );
                Ty::Bool
            }
        }
    }

    /// An arithmetic operator: both operands and the result have one type that satisfies `num`.
    /// The right operand is not checked if the left one already failed, to avoid a second error.
    fn numeric(&mut self, need: Need, lhs: Range<usize>, rhs: Range<usize>, lt: &Ty, rt: &Ty) -> Ty {
        let op_span = need.op_span.clone();
        let result = self.fresh_need(need);
        let before = self.diags.len();
        self.unify(
            &result,
            lt,
            &Reason {
                span: lhs.clone(),
                origin: Some((op_span, "this operator")),
                desc: "this operand",
            },
        );
        if self.diags.len() == before {
            self.unify(
                &result,
                rt,
                &Reason {
                    span: rhs,
                    origin: Some((lhs, "this operand")),
                    desc: "this operand",
                },
            );
        }
        result
    }

    fn if_expr(&mut self, kw: &Range<usize>, cond: &Expr, then: &Block, els: Option<&Expr>) -> Ty {
        let ct = self.expr(cond);
        self.unify(
            &Ty::Bool,
            &ct,
            &Reason {
                span: cond.span.clone(),
                origin: Some((kw.clone(), "this `if`")),
                desc: "this condition",
            },
        );
        let tt = self.block(then);
        match els {
            None => {
                self.unify(
                    &Ty::Unit,
                    &tt,
                    &Reason {
                        span: then.span.clone(),
                        origin: Some((kw.clone(), "this `if` without `else`")),
                        desc: "this branch",
                    },
                );
                Ty::Unit
            }
            Some(e) => {
                let et = self.expr(e);
                self.unify(
                    &tt,
                    &et,
                    &Reason {
                        span: e.span.clone(),
                        origin: Some((then.span.clone(), "this branch")),
                        desc: "this branch",
                    },
                );
                tt
            }
        }
    }

    /// Gives every still unbound variable from `start` on that carries `num` the type `int` (SPEC 6.5).
    /// Used for the body of `pub fn main()`; a test body (M1 ticket #12) calls it the same way.
    fn default_nums_from(&mut self, start: usize) {
        for v in start..self.subst.len() {
            if self.subst[v].is_none() && self.cons[v].iter().any(|n| n.constraint == Constraint::Num) {
                self.subst[v] = Some(Ty::Int);
            }
        }
    }

    fn check_operands(&mut self) {
        for (span, ty, kind) in std::mem::take(&mut self.operands) {
            let t = self.zonk(&ty);
            let ok = match kind {
                Compare::Eq => matches!(t, Ty::Int | Ty::Float | Ty::Str | Ty::Bool | Ty::Unit | Ty::Var(_)),
                Compare::Ord => matches!(t, Ty::Int | Ty::Float | Ty::Str | Ty::Var(_)),
            };
            if !ok {
                let expected = match kind {
                    Compare::Eq => "int, float, string, bool or (), found",
                    Compare::Ord => "int, float or string, found",
                };
                let shown = self.show(&t);
                self.error("E0301", format!("expected {expected} {shown}"), span, vec![]);
            }
        }
    }

    // ----- initialisation order -----------------------------------------------------------------

    /// The order in which the top-level lets are initialised (item indices): each let comes after
    /// the lets it needs, where a let needs the lets its value reaches through the bodies of the
    /// functions it refers to. A cycle is E0204.
    fn order_inits(&mut self) -> Vec<usize> {
        let items = self.items;
        let n = items.len();
        let lets: Vec<usize> = (0..n).filter(|&i| matches!(items[i], Item::Let(_))).collect();

        let mut deps: Vec<Vec<usize>> = vec![Vec::new(); n];
        for &l in &lets {
            let mut seen = vec![false; n];
            let mut stack = vec![l];
            while let Some(i) = stack.pop() {
                for &j in &self.refs[i] {
                    if seen[j] {
                        continue;
                    }
                    seen[j] = true;
                    if matches!(items[j], Item::Let(_)) {
                        deps[l].push(j);
                    } else {
                        stack.push(j);
                    }
                }
            }
        }

        let mut state = vec![Visit::New; n];
        let mut path = Vec::new();
        let mut order = Vec::new();
        for &l in &lets {
            if state[l] == Visit::New {
                self.visit_init(l, &deps, &mut state, &mut path, &mut order);
            }
        }
        order
    }

    fn visit_init(
        &mut self,
        l: usize,
        deps: &[Vec<usize>],
        state: &mut [Visit],
        path: &mut Vec<usize>,
        order: &mut Vec<usize>,
    ) {
        state[l] = Visit::OnPath;
        path.push(l);
        for &m in &deps[l] {
            match state[m] {
                Visit::New => self.visit_init(m, deps, state, path, order),
                Visit::OnPath => {
                    let start = path.iter().position(|&x| x == m).expect("m is on the path");
                    let cycle = path[start..].to_vec();
                    self.report_cycle(&cycle);
                }
                Visit::Done => {}
            }
        }
        path.pop();
        state[l] = Visit::Done;
        order.push(l);
    }

    /// E0204 for a cycle of lets, each labelled with the let it needs next.
    fn report_cycle(&mut self, cycle: &[usize]) {
        let labels = cycle
            .iter()
            .enumerate()
            .map(|(k, &i)| {
                let next = cycle[(k + 1) % cycle.len()];
                (
                    name_span(&self.items[i]),
                    format!("`{}` needs `{}`", let_name(&self.items[i]), let_name(&self.items[next])),
                )
            })
            .collect();
        let primary = name_span(&self.items[cycle[0]]);
        self.error(
            "E0204",
            "cyclic initialization of top-level let".into(),
            primary,
            labels,
        );
    }

    // ----- type variables -----------------------------------------------------------------------

    fn fresh(&mut self) -> Ty {
        self.subst.push(None);
        self.cons.push(Vec::new());
        self.levels.push(self.level);
        self.origin.push(None);
        Ty::Var((self.subst.len() - 1) as u32)
    }

    /// A fresh variable that carries one constraint.
    fn fresh_need(&mut self, need: Need) -> Ty {
        let t = self.fresh();
        if let Ty::Var(v) = t {
            self.cons[v as usize].push(need);
        }
        t
    }

    /// Follows variable bindings at the top level only.
    fn shallow(&self, t: &Ty) -> Ty {
        let mut t = t.clone();
        loop {
            let next = match &t {
                Ty::Var(v) => self.subst[*v as usize].clone(),
                _ => None,
            };
            match next {
                Some(n) => t = n,
                None => return t,
            }
        }
    }

    /// The type with all bindings substituted.
    fn zonk(&self, t: &Ty) -> Ty {
        match self.shallow(t) {
            Ty::Fn(params, ret) => Ty::Fn(
                params.iter().map(|p| self.zonk(p)).collect(),
                Box::new(self.zonk(&ret)),
            ),
            other => other,
        }
    }

    /// The unbound variables of a type, in order of appearance.
    fn free_vars(&self, t: &Ty, out: &mut Vec<u32>) {
        match self.shallow(t) {
            Ty::Var(v) => {
                if !out.contains(&v) {
                    out.push(v);
                }
            }
            Ty::Fn(params, ret) => {
                for p in &params {
                    self.free_vars(p, out);
                }
                self.free_vars(&ret, out);
            }
            _ => {}
        }
    }

    fn occurs(&self, v: u32, t: &Ty) -> bool {
        match self.shallow(t) {
            Ty::Var(w) => w == v,
            Ty::Fn(params, ret) => params.iter().any(|p| self.occurs(v, p)) || self.occurs(v, &ret),
            _ => false,
        }
    }

    /// Lowers the level of every variable in `t` to the current level (at most): they escape a `let`
    /// that is not generalised, so no enclosing generalisation may quantify them away.
    fn demote(&mut self, t: &Ty) {
        let level = self.level;
        self.lower_levels(t, level);
    }

    fn lower_levels(&mut self, t: &Ty, level: u32) {
        let mut vars = Vec::new();
        self.free_vars(t, &mut vars);
        for v in vars {
            let l = &mut self.levels[v as usize];
            *l = (*l).min(level);
        }
    }

    /// Quantifies the variables of `t` above the current level (SPEC 6.2).
    fn generalize(&mut self, t: &Ty) -> Scheme {
        let mut vars = Vec::new();
        self.free_vars(t, &mut vars);
        let level = self.level;
        let vars = vars
            .into_iter()
            .filter(|&v| self.levels[v as usize] > level)
            .map(|v| (v, self.cons[v as usize].clone()))
            .collect();
        Scheme {
            vars,
            ty: self.zonk(t),
        }
    }

    /// A copy of a scheme with fresh variables (and their constraints) at the current level.
    fn instantiate(&mut self, s: &Scheme) -> Ty {
        let mut map = HashMap::new();
        for (v, needs) in &s.vars {
            let fresh = self.fresh();
            if let Ty::Var(w) = fresh {
                self.cons[w as usize] = needs.iter().map(|n| Need { from_scheme: true, ..n.clone() }).collect();
            }
            map.insert(*v, fresh);
        }
        self.substitute(&s.ty, &map)
    }

    fn substitute(&self, t: &Ty, map: &HashMap<u32, Ty>) -> Ty {
        match self.shallow(t) {
            Ty::Var(v) => map.get(&v).cloned().unwrap_or(Ty::Var(v)),
            Ty::Fn(params, ret) => Ty::Fn(
                params.iter().map(|p| self.substitute(p, map)).collect(),
                Box::new(self.substitute(&ret, map)),
            ),
            other => other,
        }
    }

    fn try_unify(&mut self, a: &Ty, b: &Ty, reason: &Reason) -> Result<(), Clash> {
        let sa = self.shallow(a);
        let sb = self.shallow(b);
        match (&sa, &sb) {
            (Ty::Var(x), Ty::Var(y)) if x == y => Ok(()),
            (Ty::Var(x), _) => self.bind(*x, &sb, reason),
            (_, Ty::Var(y)) => self.bind(*y, &sa, reason),
            (Ty::Int, Ty::Int)
            | (Ty::Float, Ty::Float)
            | (Ty::Str, Ty::Str)
            | (Ty::Bool, Ty::Bool)
            | (Ty::Unit, Ty::Unit) => Ok(()),
            (Ty::Fn(ps, r), Ty::Fn(qs, s)) if ps.len() == qs.len() => {
                for (p, q) in ps.iter().zip(qs.iter()) {
                    self.try_unify(p, q, reason)?;
                }
                self.try_unify(r, s, reason)
            }
            _ => Err(Clash::Mismatch(a.clone(), b.clone())),
        }
    }

    /// Binds the root variable `v` to `t` (shallow). The binding records its origin, moves the
    /// levels and constraints, and checks constraints against a concrete type. The binding is made
    /// even when a constraint fails, so that one mistake is reported once.
    fn bind(&mut self, v: u32, t: &Ty, reason: &Reason) -> Result<(), Clash> {
        if self.occurs(v, t) {
            return Err(Clash::Infinite(v, t.clone()));
        }
        let text = match t {
            Ty::Var(_) => format!("the same type because of {}", reason.desc),
            _ => format!("{} because of {}", self.show(t), reason.desc),
        };
        self.origin[v as usize] = Some((reason.span.clone(), text));
        let level = self.levels[v as usize];
        self.lower_levels(t, level);
        let needs = std::mem::take(&mut self.cons[v as usize]);
        self.subst[v as usize] = Some(t.clone());
        match t {
            Ty::Var(w) => {
                self.cons[*w as usize].extend(needs);
                Ok(())
            }
            _ => match needs.into_iter().find(|n| !n.constraint.holds(t)) {
                Some(need) => Err(Clash::Unsatisfied(need, t.clone())),
                None => Ok(()),
            },
        }
    }

    /// Unifies the expected type with the found one, reporting the failure at the reason's span.
    fn unify(&mut self, expected: &Ty, found: &Ty, reason: &Reason) {
        match self.try_unify(expected, found, reason) {
            Ok(()) => {}
            Err(Clash::Unsatisfied(need, t)) => self.report_unsatisfied(&need, &t, reason.span.clone()),
            Err(Clash::Infinite(v, t)) => self.report_infinite(v, &t, reason),
            Err(Clash::Mismatch(a, b)) => self.report_mismatch(expected, found, &a, &b, reason),
        }
    }

    /// `T does not support OP` (E0310). For `string` with `+` the fix is `..`.
    fn report_unsatisfied(&mut self, need: &Need, t: &Ty, span: Range<usize>) {
        let shown = self.show(t);
        let message = format!("{shown} does not support {}", need.op);
        let (notes, fixes) = match (t, need.op) {
            (Ty::Str, "+") => (
                vec!["use .. to concatenate strings".to_string()],
                vec![("replace + with ..".to_string(), need.op_span.clone(), "..".to_string())],
            ),
            (Ty::Str, "+=") => (
                vec!["use `x = x .. y` to concatenate strings".to_string()],
                vec![],
            ),
            _ => (vec![], vec![]),
        };
        let labels = if need.from_scheme {
            vec![(need.op_span.clone(), format!("{} required by this {}", need.constraint.text(), need.op))]
        } else {
            vec![]
        };
        self.push("E0310", message, span, labels, notes, fixes);
    }

    /// E0311: a variable would have to contain itself. The message names the variable and its type.
    fn report_infinite(&mut self, v: u32, t: &Ty, reason: &Reason) {
        let var = Ty::Var(v);
        let (names, wh) = self.render(&[&var, t]);
        let message = format!("cannot construct the infinite type {} = {}{wh}", names[0], names[1]);
        let labels = self.chain(&var);
        self.push("E0311", message, reason.span.clone(), labels, vec![], vec![]);
    }

    fn report_mismatch(&mut self, expected: &Ty, found: &Ty, a: &Ty, b: &Ty, reason: &Reason) {
        let (names, wh) = self.render(&[expected, found]);
        let (e, f) = (&names[0], &names[1]);
        let mut labels = match &reason.origin {
            Some((span, desc)) => vec![(span.clone(), format!("{e} expected because of {desc}"))],
            None => vec![],
        };
        // The origin chain of both sides, nearest first, at most four labels: where the conflicting
        // types came from. The direct labels above are kept as they are.
        let mut chained = 0;
        for list in [self.chain(expected), self.chain(found), self.chain(a), self.chain(b)] {
            for label in list {
                let known = labels.iter().any(|l| l.0 == label.0);
                if !known && chained < 4 {
                    labels.push(label);
                    chained += 1;
                }
            }
        }
        let mut notes = Vec::new();
        let mut fixes = Vec::new();
        let (ze, zf) = (self.zonk(expected), self.zonk(found));
        if matches!((&ze, &zf), (Ty::Int, Ty::Float) | (Ty::Float, Ty::Int)) {
            notes.push("int and float are never converted implicitly".to_string());
            // The int side is the expected side when it is `e`, and the found side otherwise.
            let int_side = if ze == Ty::Int {
                reason.origin.as_ref().map(|(span, _)| span.clone())
            } else {
                Some(reason.span.clone())
            };
            if let Some(span) = int_side.filter(|s| self.int_lits.contains(s)) {
                let lit = &self.text[span.clone()];
                fixes.push((format!("write {lit}.0"), span, format!("{lit}.0")));
            }
        }
        self.push(
            "E0301",
            format!("expected {e}, found {f}{wh}"),
            reason.span.clone(),
            labels,
            notes,
            fixes,
        );
    }

    /// The origin records along the bindings of a type: the variable's own binding first, then the
    /// variables it is bound to. At most 4 entries.
    fn chain(&self, t: &Ty) -> Vec<(Range<usize>, String)> {
        let mut out = Vec::new();
        let mut t = t.clone();
        loop {
            let v = match &t {
                Ty::Var(v) => *v as usize,
                _ => break,
            };
            if let Some((span, text)) = &self.origin[v] {
                out.push((span.clone(), text.clone()));
            }
            match &self.subst[v] {
                Some(next) => t = next.clone(),
                None => break,
            }
        }
        out.truncate(4);
        out
    }

    /// Renders the types of one message with shared variable names (a, b, c, ...), in order of first
    /// appearance. Returns the rendered types, and the trailing `where` clause for the constraints of
    /// the named variables (empty if there are none).
    fn render(&self, tys: &[&Ty]) -> (Vec<String>, String) {
        let mut names: Vec<u32> = Vec::new();
        let texts = tys
            .iter()
            .map(|t| {
                let z = self.zonk(t);
                self.render_ty(&z, &mut names)
            })
            .collect();
        let mut clauses = Vec::new();
        for (i, v) in names.iter().enumerate() {
            for need in &self.cons[*v as usize] {
                clauses.push(format!("{} {}", need.constraint.text(), letter_name(i)));
            }
        }
        let wh = if clauses.is_empty() {
            String::new()
        } else {
            format!(" where {}", clauses.join(", "))
        };
        (texts, wh)
    }

    fn render_ty(&self, t: &Ty, names: &mut Vec<u32>) -> String {
        match t {
            Ty::Int => "int".into(),
            Ty::Float => "float".into(),
            Ty::Str => "string".into(),
            Ty::Bool => "bool".into(),
            Ty::Unit => "()".into(),
            Ty::Fn(params, ret) => {
                let ps: Vec<String> = params.iter().map(|p| self.render_ty(p, names)).collect();
                format!("fn({}) -> {}", ps.join(", "), self.render_ty(ret, names))
            }
            Ty::Var(v) => {
                let index = match names.iter().position(|x| x == v) {
                    Some(i) => i,
                    None => {
                        names.push(*v);
                        names.len() - 1
                    }
                };
                letter_name(index)
            }
        }
    }

    /// One type rendered alone, with its `where` clause.
    fn show(&self, t: &Ty) -> String {
        let (mut texts, wh) = self.render(&[t]);
        format!("{}{wh}", texts.remove(0))
    }

    fn error(&mut self, code: &'static str, message: String, span: Range<usize>, labels: Vec<(Range<usize>, String)>) {
        self.push(code, message, span, labels, vec![], vec![]);
    }

    /// Records a diagnostic. A fix is given as (message, span to replace, new text).
    fn push(
        &mut self,
        code: &'static str,
        message: String,
        span: Range<usize>,
        labels: Vec<(Range<usize>, String)>,
        notes: Vec<String>,
        fixes: Vec<(String, Range<usize>, String)>,
    ) {
        let mut d = diagnostic(self.path, self.text, code, message, span, labels);
        d.notes = notes;
        d.fixes = fixes
            .into_iter()
            .map(|(message, range, text)| Fix {
                message,
                edits: vec![Edit {
                    file: self.path.to_string(),
                    span: span_of(self.text, range),
                    text,
                }],
            })
            .collect();
        self.diags.push(d);
    }
}
