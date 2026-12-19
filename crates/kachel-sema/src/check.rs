//! The checker: resolves names and infers types for one file (monomorphic: top-level functions are
//! not generalised yet; `print` is instantiated at each use).

use crate::types::Ty;
use crate::{diagnostic, Builtin, Model, Res};
use kachel_diag::{span_of, Diagnostic, Edit, Fix};
use kachel_syntax::ast::*;
use std::collections::HashMap;
use std::ops::Range;

/// Where a unification happened: the offending expression, and optionally the origin of the
/// expected type with a short description (used as a label, e.g. "this annotation").
struct Reason {
    span: Range<usize>,
    origin: Option<(Range<usize>, &'static str)>,
}

fn reason(span: Range<usize>) -> Reason {
    Reason { span, origin: None }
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
}

/// A constraint a type variable carries, with the operator that asked for it (for the message).
#[derive(Debug, Clone)]
struct Need {
    constraint: Constraint,
    op: &'static str,
    op_span: Range<usize>,
}

/// Why a unification failed: the types clash, or a constraint of a variable is not satisfied.
enum Clash {
    Mismatch,
    Unsatisfied(Need, Ty),
}

/// The check that an operand of a comparison has to pass once all types are known.
#[derive(Clone, Copy)]
enum Compare {
    Eq,
    Ord,
}

fn ty_of(t: &TypeExpr) -> Ty {
    match t.kind {
        TypeKind::Int => Ty::Int,
        TypeKind::Float => Ty::Float,
        TypeKind::Bool => Ty::Bool,
        TypeKind::String => Ty::Str,
        TypeKind::Unit => Ty::Unit,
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

pub(crate) fn check_file(path: &str, text: &str, file: &File, node_count: usize) -> (Vec<Diagnostic>, Model) {
    let mut c = Checker {
        path,
        text,
        items: &file.items,
        types: vec![None; node_count],
        res: vec![None; node_count],
        subst: Vec::new(),
        cons: Vec::new(),
        diags: Vec::new(),
        top: HashMap::new(),
        item_tys: Vec::new(),
        param_spans: Vec::new(),
        scopes: Vec::new(),
        ret: None,
        current_let: None,
        operands: Vec::new(),
        int_lits: Vec::new(),
    };
    c.collect_items();
    for (i, item) in file.items.iter().enumerate() {
        match item {
            Item::Fn(f) => c.check_fn(i, f),
            Item::Let(l) => c.check_let(i, l),
        }
    }
    c.default_nums();
    c.check_operands();
    let types = c
        .types
        .iter()
        .map(|t| t.as_ref().map_or(Ty::Unit, |t| c.zonk(t)))
        .collect();
    let model = Model {
        types,
        res: c.res.clone(),
    };
    (c.diags, model)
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
    /// The constraints of each variable. Only roots (unbound variables) carry them.
    cons: Vec<Vec<Need>>,
    diags: Vec<Diagnostic>,
    /// Top-level names to item index.
    top: HashMap<String, usize>,
    /// Per item: the function type, or the type of a top-level `let`.
    item_tys: Vec<Ty>,
    /// Per item: the spans of the parameter names of a function (empty for lets).
    param_spans: Vec<Vec<Range<usize>>>,
    /// Local scopes, innermost last. Entries are (name, binding node, type).
    scopes: Vec<Vec<(String, NodeId, Ty)>>,
    /// The return type of the function being checked, with the span of its annotation if any.
    ret: Option<(Ty, Option<Range<usize>>)>,
    /// The index of the top-level `let` being checked, if any.
    current_let: Option<usize>,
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
                    let mut params = Vec::new();
                    let mut spans = Vec::new();
                    for p in &f.params {
                        let t = match &p.ty {
                            Some(t) => ty_of(t),
                            None => self.fresh(),
                        };
                        params.push(t);
                        spans.push(p.name.span.clone());
                    }
                    let ret = match &f.ret {
                        Some(t) => ty_of(t),
                        None => self.fresh(),
                    };
                    self.item_tys.push(Ty::Fn(params, Box::new(ret)));
                    self.param_spans.push(spans);
                    self.declare(i, &f.name);
                }
                Item::Let(l) => {
                    let t = match &l.ty {
                        Some(t) => ty_of(t),
                        None => self.fresh(),
                    };
                    self.item_tys.push(t);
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

    fn check_fn(&mut self, index: usize, f: &FnItem) {
        let (params, ret) = match &self.item_tys[index] {
            Ty::Fn(params, ret) => (params.clone(), (**ret).clone()),
            other => unreachable!("a function item has a function type, found {other}"),
        };
        let bindings = f
            .params
            .iter()
            .zip(params)
            .map(|(p, t)| (p.name.name.clone(), p.id, t))
            .collect();
        self.scopes = vec![bindings];
        let origin = f.ret.as_ref().map(|t| t.span.clone());
        self.ret = Some((ret.clone(), origin.clone()));
        let body = self.block(&f.body);
        let body_reason = Reason {
            span: f.body.span.clone(),
            origin: origin.map(|o| (o, "this return type")),
        };
        self.unify(&ret, &body, &body_reason);
        self.scopes.clear();
        self.ret = None;
    }

    fn check_let(&mut self, index: usize, l: &LetItem) {
        self.current_let = Some(index);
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
            },
        );
        self.current_let = None;
    }

    // ----- blocks and statements ----------------------------------------------------------------

    fn block(&mut self, b: &Block) -> Ty {
        self.scopes.push(Vec::new());
        let mut result = Ty::Unit;
        for s in &b.stmts {
            result = match s {
                Stmt::Let { pattern, ty, value, .. } => {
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
                                },
                            );
                            at
                        }
                        None => vt,
                    };
                    if let Pattern::Bind { name, id } = pattern {
                        if let Some(scope) = self.scopes.last_mut() {
                            scope.push((name.name.clone(), *id, bound));
                        }
                    }
                    Ty::Unit
                }
                Stmt::Return { value, span } => {
                    let vt = match value {
                        Some(v) => self.expr(v),
                        None => Ty::Unit,
                    };
                    let at = value.as_ref().map_or(span.clone(), |v| v.span.clone());
                    if let Some((ret, origin)) = self.ret.clone() {
                        self.unify(
                            &ret,
                            &vt,
                            &Reason {
                                span: at,
                                origin: origin.map(|o| (o, "this return type")),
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
                            op: "-",
                            op_span: op_span.clone(),
                        });
                        self.unify(
                            &a,
                            &t,
                            &Reason {
                                span: operand.span.clone(),
                                origin: Some((op_span.clone(), "this operator")),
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
        };
        self.types[e.id.0 as usize] = Some(ty.clone());
        ty
    }

    fn lookup_local(&self, name: &str) -> Option<(NodeId, Ty)> {
        for scope in self.scopes.iter().rev() {
            for (n, id, t) in scope.iter().rev() {
                if n == name {
                    return Some((*id, t.clone()));
                }
            }
        }
        None
    }

    fn name(&mut self, e: &Expr, name: &str) -> Ty {
        if let Some((id, ty)) = self.lookup_local(name) {
            self.res[e.id.0 as usize] = Some(Res::Local(id));
            return ty;
        }
        if let Some(&index) = self.top.get(name) {
            if let Some(current) = self.current_let {
                if index >= current && matches!(self.items[index], Item::Let(_)) {
                    self.error(
                        "E0201",
                        format!("undefined name `{name}`"),
                        e.span.clone(),
                        vec![(
                            e.span.clone(),
                            "this value is set later in the file, so it is not in scope yet".into(),
                        )],
                    );
                    return self.fresh();
                }
            }
            self.res[e.id.0 as usize] = Some(Res::Item(index));
            return self.item_tys[index].clone();
        }
        if name == "print" {
            self.res[e.id.0 as usize] = Some(Res::Builtin(Builtin::Print));
            let v = self.fresh();
            return Ty::Fn(vec![v], Box::new(Ty::Unit));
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
                        },
                    );
                }
                *ret
            }
            Ty::Var(_) => {
                let params: Vec<Ty> = args.iter().map(|_| self.fresh()).collect();
                let ret = self.fresh();
                let shape = Ty::Fn(params.clone(), Box::new(ret.clone()));
                self.unify(&callee_ty, &shape, &reason(callee.span.clone()));
                for ((p, a), arg) in params.iter().zip(arg_tys.iter()).zip(args) {
                    self.unify(p, a, &reason(arg.span.clone()));
                }
                ret
            }
            other => {
                self.error(
                    "E0303",
                    format!("called value is not a function, found {other}"),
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
                    },
                );
                self.unify(
                    &Ty::Str,
                    &rt,
                    &Reason {
                        span: rhs.span.clone(),
                        origin,
                    },
                );
                Ty::Str
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                let need = Need {
                    constraint: Constraint::Num,
                    op: op_text(op),
                    op_span: op_span.clone(),
                };
                self.numeric(need, lhs, rhs, &lt, &rt)
            }
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::Eq | BinOp::Ne => {
                self.unify(
                    &lt,
                    &rt,
                    &Reason {
                        span: rhs.span.clone(),
                        origin: Some((lhs.span.clone(), "this operand")),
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
                    },
                );
                self.unify(
                    &Ty::Bool,
                    &rt,
                    &Reason {
                        span: rhs.span.clone(),
                        origin: op_origin,
                    },
                );
                Ty::Bool
            }
        }
    }

    /// An arithmetic operator: both operands and the result have one type that satisfies `num`.
    /// The right operand is not checked if the left one already failed, to avoid a second error.
    fn numeric(&mut self, need: Need, lhs: &Expr, rhs: &Expr, lt: &Ty, rt: &Ty) -> Ty {
        let op_span = need.op_span.clone();
        let result = self.fresh_need(need);
        let before = self.diags.len();
        self.unify(
            &result,
            lt,
            &Reason {
                span: lhs.span.clone(),
                origin: Some((op_span, "this operator")),
            },
        );
        if self.diags.len() == before {
            self.unify(
                &result,
                rt,
                &Reason {
                    span: rhs.span.clone(),
                    origin: Some((lhs.span.clone(), "this operand")),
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
                    },
                );
                tt
            }
        }
    }

    /// Gives every still unbound variable that carries `num` the type `int` (SPEC 6.5).
    fn default_nums(&mut self) {
        for v in 0..self.subst.len() {
            if self.subst[v].is_none() && self.cons[v].iter().any(|n| n.constraint == Constraint::Num) {
                self.subst[v] = Some(Ty::Int);
            }
        }
    }

    fn check_operands(&mut self) {
        for (span, ty, kind) in std::mem::take(&mut self.operands) {
            let t = self.zonk(&ty);
            let (ok, expected) = match kind {
                Compare::Eq => (
                    matches!(t, Ty::Int | Ty::Float | Ty::Str | Ty::Bool | Ty::Unit | Ty::Var(_)),
                    "int, float, string, bool or (), found",
                ),
                Compare::Ord => (
                    matches!(t, Ty::Int | Ty::Float | Ty::Str | Ty::Var(_)),
                    "int, float or string, found",
                ),
            };
            if !ok {
                self.error("E0301", format!("expected {expected} {t}"), span, vec![]);
            }
        }
    }

    // ----- unification --------------------------------------------------------------------------

    fn fresh(&mut self) -> Ty {
        self.subst.push(None);
        self.cons.push(Vec::new());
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

    fn occurs(&self, v: u32, t: &Ty) -> bool {
        match self.shallow(t) {
            Ty::Var(w) => w == v,
            Ty::Fn(params, ret) => params.iter().any(|p| self.occurs(v, p)) || self.occurs(v, &ret),
            _ => false,
        }
    }

    fn try_unify(&mut self, a: &Ty, b: &Ty) -> Result<(), Clash> {
        let a = self.shallow(a);
        let b = self.shallow(b);
        match (&a, &b) {
            (Ty::Var(x), Ty::Var(y)) if x == y => Ok(()),
            (Ty::Var(x), _) => self.bind(*x, &b),
            (_, Ty::Var(y)) => self.bind(*y, &a),
            (Ty::Int, Ty::Int)
            | (Ty::Float, Ty::Float)
            | (Ty::Str, Ty::Str)
            | (Ty::Bool, Ty::Bool)
            | (Ty::Unit, Ty::Unit) => Ok(()),
            (Ty::Fn(ps, r), Ty::Fn(qs, s)) if ps.len() == qs.len() => {
                for (p, q) in ps.iter().zip(qs.iter()) {
                    self.try_unify(p, q)?;
                }
                self.try_unify(r, s)
            }
            _ => Err(Clash::Mismatch),
        }
    }

    /// Binds the root variable `v` to `t` (shallow). Constraints move to a variable, or are checked
    /// against a concrete type. The binding is made even when a constraint fails, so that one
    /// mistake is reported once.
    fn bind(&mut self, v: u32, t: &Ty) -> Result<(), Clash> {
        if self.occurs(v, t) {
            return Err(Clash::Mismatch);
        }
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
        match self.try_unify(expected, found) {
            Ok(()) => {}
            Err(Clash::Unsatisfied(need, t)) => self.report_unsatisfied(&need, &t, reason.span.clone()),
            Err(Clash::Mismatch) => self.report_mismatch(expected, found, reason),
        }
    }

    /// `T does not support OP` (E0310). For `string` with `+` the fix is `..`.
    fn report_unsatisfied(&mut self, need: &Need, t: &Ty, span: Range<usize>) {
        let message = format!("{t} does not support {}", need.op);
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
        self.push("E0310", message, span, vec![], notes, fixes);
    }

    fn report_mismatch(&mut self, expected: &Ty, found: &Ty, reason: &Reason) {
        let e = self.zonk(expected);
        let f = self.zonk(found);
        let labels = match &reason.origin {
            Some((span, desc)) => vec![(span.clone(), format!("{e} expected because of {desc}"))],
            None => vec![],
        };
        let mut notes = Vec::new();
        let mut fixes = Vec::new();
        if matches!((&e, &f), (Ty::Int, Ty::Float) | (Ty::Float, Ty::Int)) {
            notes.push("int and float are never converted implicitly".to_string());
            // The int side is the expected side when it is `e`, and the found side otherwise.
            let int_side = if e == Ty::Int {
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
            format!("expected {e}, found {f}"),
            reason.span.clone(),
            labels,
            notes,
            fixes,
        );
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
