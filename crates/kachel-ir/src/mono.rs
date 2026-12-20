//! Monomorphization (ADR 0044, Part A): the typed IR of a program becomes one copy of each function per concrete type
//! arguments, the instances. Every type and row variable of an instance's function is replaced by a concrete type, so
//! every operator and native call of the body has concrete types, and the JIT compiles each instance on its own.
//!
//! An instance is a function (or a lambda) of the program with a substitution `σ` of its variables: the variables of its
//! type and of its body, in ascending id order, which is also the order of `Instance::type_args`. A call of a function
//! item gets the instance that the callee's type, matched against the concrete type at the call site, gives (as the
//! interpreter does, `kachel_rt::subst`). A lambda is an instance of its creating instance's substitution. A variable
//! that no match binds is `unit`, as in the interpreter.

use crate::{Arm, Child, Expr, ExprKind, FnId, Function, Program, Stmt, StrPart, Ty};
use kachel_rt::subst::{self, Subst};
use std::collections::{BTreeSet, HashMap};

/// One instance: a function or lambda of the program with concrete types.
#[derive(Debug, Clone)]
pub struct Instance {
    /// The function of the program this is an instance of: its index in `Program::functions`.
    pub function: FnId,
    /// The name as dumps show it: `name[t1, t2]`, or `name` when the function has no type variables.
    pub name: String,
    /// The concrete type of each variable of the function, in ascending variable order (the order of `name`).
    pub type_args: Vec<Ty>,
    /// The function with its concrete types: its type and the types of its body are concrete. Its name, file, parameters,
    /// slots and captures are the function's.
    pub func: Function,
}

/// The monomorphized program: the instances reached from the initializers and the entries given to `monomorphize`.
#[derive(Debug, Clone)]
pub struct MonoProgram {
    /// Every instance, in the order they were made (the ids of `ExprKind::Instance` and `LambdaInstance`).
    pub instances: Vec<Instance>,
    /// The number of top-level `let` globals.
    pub global_count: usize,
    /// The initializers that run, in order: (global index, instance). A source (ADR 0027) has none.
    pub inits: Vec<(usize, usize)>,
    /// The entries given to `monomorphize`, in order: (function, instance). An entry has no parameters.
    pub entries: Vec<(FnId, usize)>,
    /// The components of the program: (name, instance of the component's function).
    pub components: Vec<(String, usize)>,
}

impl MonoProgram {
    /// The instance of the entry `function`, if `function` was given to `monomorphize`.
    pub fn entry(&self, function: FnId) -> Option<usize> {
        self.entries.iter().find(|(f, _)| *f == function).map(|(_, instance)| *instance)
    }
}

/// Monomorphizes what is reached from the initializers (without the sources), the components and `entries`.
pub fn monomorphize(program: &Program, entries: &[FnId]) -> MonoProgram {
    let mut mono = Mono {
        program,
        instances: Vec::new(),
        substs: Vec::new(),
        keys: HashMap::new(),
        queue: Vec::new(),
    };
    let inits = program
        .inits
        .iter()
        .filter(|(global, _)| program.source_of(*global).is_none())
        .map(|(global, function)| (*global, mono.instance(*function, &Subst::new())))
        .collect();
    let entries = entries
        .iter()
        .map(|function| (*function, mono.instance(*function, &Subst::new())))
        .collect();
    let components = program
        .components
        .iter()
        .map(|component| (component.name.clone(), mono.instance(component.function, &Subst::new())))
        .collect();
    mono.drain();
    MonoProgram {
        instances: mono.instances,
        global_count: program.global_count,
        inits,
        entries,
        components,
    }
}

/// The state of one monomorphization.
struct Mono<'p> {
    program: &'p Program,
    instances: Vec<Instance>,
    /// The substitution of each instance over the variables of its function (see `vars_of`).
    substs: Vec<Subst>,
    /// The instance of each (function, type arguments) pair.
    keys: HashMap<(FnId, Vec<Ty>), usize>,
    /// The instances whose bodies are not made yet.
    queue: Vec<usize>,
}

impl<'p> Mono<'p> {
    /// The instance of function `function` under `s`. A variable of the function that `s` does not bind is `unit`.
    fn instance(&mut self, function: FnId, s: &Subst) -> usize {
        let program = self.program;
        let mut subst = Subst::new();
        for var in vars_of(program, function) {
            let ty = s.get(&var).map(|t| subst::close(t, &Subst::new())).unwrap_or(Ty::Unit);
            subst.insert(var, ty);
        }
        let type_args: Vec<Ty> = subst.values().cloned().collect();
        if let Some(id) = self.keys.get(&(function, type_args.clone())) {
            return *id;
        }
        let func = &program.functions[function];
        let name = if type_args.is_empty() {
            func.name.clone()
        } else {
            let args: Vec<String> = type_args.iter().map(|t| t.to_string()).collect();
            format!("{}[{}]", func.name, args.join(", "))
        };
        let id = self.instances.len();
        self.instances.push(Instance {
            function,
            name,
            type_args: type_args.clone(),
            func: func.clone(),
        });
        self.substs.push(subst);
        self.keys.insert((function, type_args), id);
        self.queue.push(id);
        id
    }

    /// The instance of the function item `function` called at the concrete type `callee_ty` (or used as a value of it).
    /// The function's type is matched one-way against `callee_ty`; a non-function type binds nothing.
    fn item_instance(&mut self, function: FnId, callee_ty: &Ty) -> usize {
        let program = self.program;
        let generic = &program.functions[function].ty;
        let mut s = Subst::new();
        if matches!(generic, Ty::Fn(..)) && matches!(callee_ty, Ty::Fn(..)) {
            let matched = subst::matches(generic, callee_ty, &mut s);
            debug_assert!(matched, "the callee's type matches the type of its function");
        }
        self.instance(function, &s)
    }

    /// Makes the bodies of the queued instances, until there are none left. Bodies make new instances, so this loops.
    fn drain(&mut self) {
        let program = self.program;
        while let Some(id) = self.queue.pop() {
            let function = self.instances[id].function;
            let s = self.substs[id].clone();
            let func = &program.functions[function];
            let body = self.rewrite(&func.body, &s);
            let ty = subst::close(&func.ty, &s);
            self.instances[id].func.ty = ty;
            self.instances[id].func.body = body;
        }
    }

    /// The expression `e` under `s`: its type is concrete, and each function, lambda and call of a function item refers
    /// to its instance.
    fn rewrite(&mut self, e: &Expr, s: &Subst) -> Expr {
        let ty = subst::close(&e.ty, s);
        let kind = match &e.kind {
            ExprKind::Function(function) => ExprKind::Instance(self.item_instance(*function, &ty)),
            ExprKind::Lambda { func, captures } => ExprKind::LambdaInstance {
                instance: self.instance(*func, s),
                captures: captures.clone(),
            },
            ExprKind::Call { callee, args, tail } => {
                let callee = match &callee.kind {
                    ExprKind::Function(function) => {
                        let callee_ty = subst::close(&callee.ty, s);
                        Expr {
                            kind: ExprKind::Instance(self.item_instance(*function, &callee_ty)),
                            ty: callee_ty,
                            span: callee.span,
                        }
                    }
                    _ => self.rewrite(callee, s),
                };
                let args = args.iter().map(|a| self.rewrite(a, s)).collect();
                ExprKind::Call {
                    callee: Box::new(callee),
                    args,
                    tail: *tail,
                }
            }
            other => self.map_children(other, s),
        };
        Expr { ty, span: e.span, kind }
    }

    /// `kind` with its child expressions rewritten. Every kind that holds no function or lambda is copied as it is.
    fn map_children(&mut self, kind: &ExprKind, s: &Subst) -> ExprKind {
        use ExprKind as K;
        match kind {
            K::Int(_)
            | K::Float(_)
            | K::Length(_)
            | K::Duration(_)
            | K::Color(_)
            | K::Bool(_)
            | K::Unit
            | K::Local(_)
            | K::Global(_)
            | K::Builtin(_)
            | K::Signal(_)
            | K::Instance(_)
            | K::LambdaInstance { .. } => kind.clone(),
            K::Function(_) | K::Lambda { .. } | K::Call { .. } => unreachable!("rewrite handles functions, lambdas and calls"),
            K::Str(parts) => K::Str(
                parts
                    .iter()
                    .map(|p| match p {
                        StrPart::Text(text) => StrPart::Text(text.clone()),
                        StrPart::Expr(x) => StrPart::Expr(self.rewrite(x, s)),
                    })
                    .collect(),
            ),
            K::Native { native, args } => K::Native {
                native: *native,
                args: self.all(args, s),
            },
            K::Tuple(items) => K::Tuple(self.all(items, s)),
            K::Array(items) => K::Array(self.all(items, s)),
            K::Index { base, index } => K::Index {
                base: self.boxed(base, s),
                index: self.boxed(index, s),
            },
            K::For { pat, iter, body } => K::For {
                pat: pat.clone(),
                iter: self.boxed(iter, s),
                body: self.boxed(body, s),
            },
            K::Record(fields) => K::Record(self.fields(fields, s)),
            K::RecordUpdate { base, fields } => K::RecordUpdate {
                base: self.boxed(base, s),
                fields: self.fields(fields, s),
            },
            K::Field { base, label } => K::Field {
                base: self.boxed(base, s),
                label: label.clone(),
            },
            K::TupleItem { base, index } => K::TupleItem {
                base: self.boxed(base, s),
                index: *index,
            },
            K::Neg(x) => K::Neg(self.boxed(x, s)),
            K::Not(x) => K::Not(self.boxed(x, s)),
            K::Binary { op, lhs, rhs } => K::Binary {
                op: *op,
                lhs: self.boxed(lhs, s),
                rhs: self.boxed(rhs, s),
            },
            K::If { cond, then, els } => K::If {
                cond: self.boxed(cond, s),
                then: self.boxed(then, s),
                els: self.boxed(els, s),
            },
            K::While { cond, body } => K::While {
                cond: self.boxed(cond, s),
                body: self.boxed(body, s),
            },
            K::Block { stmts, tail } => K::Block {
                stmts: stmts.iter().map(|st| self.stmt(st, s)).collect(),
                tail: tail.as_ref().map(|t| self.boxed(t, s)),
            },
            K::Variant { enum_id, tag, args } => K::Variant {
                enum_id: *enum_id,
                tag: *tag,
                args: self.all(args, s),
            },
            K::Try { operand, ok_tag } => K::Try {
                operand: self.boxed(operand, s),
                ok_tag: *ok_tag,
            },
            K::Assert { cond, text } => K::Assert {
                cond: self.boxed(cond, s),
                text: text.clone(),
            },
            K::JsonDecode { schema, arg } => K::JsonDecode {
                schema: schema.clone(),
                arg: self.boxed(arg, s),
            },
            K::Match { scrutinee, arms } => K::Match {
                scrutinee: self.boxed(scrutinee, s),
                arms: arms
                    .iter()
                    .map(|Arm { pat, guard, body }| Arm {
                        pat: pat.clone(),
                        guard: guard.as_ref().map(|g| self.rewrite(g, s)),
                        body: self.rewrite(body, s),
                    })
                    .collect(),
            },
            K::Element { kind, props, children } => K::Element {
                kind: kind.clone(),
                props: self.fields(props, s),
                children: children.iter().map(|c| self.child(c, s)).collect(),
            },
            K::Children(children) => K::Children(children.iter().map(|c| self.child(c, s)).collect()),
            K::NewState {
                value,
                name,
                schema,
                ty,
            } => K::NewState {
                value: self.boxed(value, s),
                name: name.clone(),
                schema: schema.clone(),
                ty: ty.clone(),
            },
            K::NewDerived { thunk, name } => K::NewDerived {
                thunk: self.boxed(thunk, s),
                name: name.clone(),
            },
        }
    }

    fn all(&mut self, items: &[Expr], s: &Subst) -> Vec<Expr> {
        items.iter().map(|x| self.rewrite(x, s)).collect()
    }

    fn boxed(&mut self, x: &Expr, s: &Subst) -> Box<Expr> {
        Box::new(self.rewrite(x, s))
    }

    fn fields(&mut self, fields: &[(std::rc::Rc<str>, Expr)], s: &Subst) -> Vec<(std::rc::Rc<str>, Expr)> {
        fields.iter().map(|(label, x)| (label.clone(), self.rewrite(x, s))).collect()
    }

    fn stmt(&mut self, st: &Stmt, s: &Subst) -> Stmt {
        match st {
            Stmt::Let { slot, value } => Stmt::Let {
                slot: *slot,
                value: self.rewrite(value, s),
            },
            Stmt::Assign { slot, value } => Stmt::Assign {
                slot: *slot,
                value: self.rewrite(value, s),
            },
            Stmt::WriteState { slot, value, name, span } => Stmt::WriteState {
                slot: *slot,
                value: self.rewrite(value, s),
                name: name.clone(),
                span: *span,
            },
            Stmt::Update {
                slot,
                root,
                path,
                value,
                span,
            } => Stmt::Update {
                slot: *slot,
                root: subst::close(root, s),
                path: path.clone(),
                value: self.rewrite(value, s),
                span: *span,
            },
            Stmt::Expr(e) => Stmt::Expr(self.rewrite(e, s)),
            Stmt::Return(e) => Stmt::Return(self.rewrite(e, s)),
            Stmt::Break => Stmt::Break,
            Stmt::Continue => Stmt::Continue,
        }
    }

    fn child(&mut self, c: &Child, s: &Subst) -> Child {
        match c {
            Child::One(e) => Child::One(self.boxed(e, s)),
            Child::Select { select, branches } => Child::Select {
                select: self.boxed(select, s),
                branches: self.all(branches, s),
            },
            Child::Each {
                items,
                key,
                body,
                key_span,
                in_place,
            } => Child::Each {
                items: self.boxed(items, s),
                key: self.boxed(key, s),
                body: self.boxed(body, s),
                key_span: *key_span,
                in_place: *in_place,
            },
        }
    }
}

/// The variables of a function's instances: those of its type and of its body (lambdas included), ascending.
/// The checker puts every variable of a body in the type of its function, so for a function item this is its type's.
fn vars_of(program: &Program, function: FnId) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    ty_vars(&program.functions[function].ty, &mut out);
    body_vars(program, &program.functions[function].body, &mut out);
    out
}

/// The variables of a type, row tails included.
pub(crate) fn ty_vars(ty: &Ty, out: &mut BTreeSet<u32>) {
    match ty {
        Ty::Var(v) => {
            out.insert(*v);
        }
        Ty::Fn(params, ret) => {
            params.iter().for_each(|p| ty_vars(p, out));
            ty_vars(ret, out);
        }
        Ty::Tuple(items) => items.iter().for_each(|t| ty_vars(t, out)),
        Ty::Record(fields, tail) => {
            fields.iter().for_each(|(_, t)| ty_vars(t, out));
            out.extend(*tail);
        }
        Ty::Enum { args, .. } => args.iter().for_each(|t| ty_vars(t, out)),
        Ty::Alias { args, ty, .. } => {
            args.iter().for_each(|t| ty_vars(t, out));
            ty_vars(ty, out);
        }
        Ty::Array(t) => ty_vars(t, out),
        Ty::Map(k, v) => {
            ty_vars(k, out);
            ty_vars(v, out);
        }
        _ => {}
    }
}

/// Every variable of the body `e`, and of the lambdas it creates (their bodies share the variables of the function).
pub(crate) fn body_vars(program: &Program, e: &Expr, out: &mut BTreeSet<u32>) {
    ty_vars(&e.ty, out);
    if let ExprKind::Lambda { func, .. } = &e.kind {
        ty_vars(&program.functions[*func].ty, out);
        body_vars(program, &program.functions[*func].body, out);
    }
    for child in children(e) {
        body_vars(program, child, out);
    }
}

/// Calls `f` on `e` and on every expression inside it, the lambdas' bodies not included.
#[cfg(test)]
pub(crate) fn walk(e: &Expr, f: &mut dyn FnMut(&Expr)) {
    f(e);
    for child in children(e) {
        walk(child, f);
    }
}

/// The expressions directly inside `e` (a lambda's body is reached through the program, not here).
pub(crate) fn children(e: &Expr) -> Vec<&Expr> {
    match &e.kind {
        ExprKind::Str(parts) => parts
            .iter()
            .filter_map(|p| match p {
                StrPart::Expr(x) => Some(x),
                StrPart::Text(_) => None,
            })
            .collect(),
        ExprKind::Call { callee, args, .. } => std::iter::once(&**callee).chain(args).collect(),
        ExprKind::Native { args, .. } | ExprKind::Tuple(args) | ExprKind::Array(args) | ExprKind::Variant { args, .. } => {
            args.iter().collect()
        }
        ExprKind::Index { base, index } => vec![&**base, &**index],
        ExprKind::For { iter, body, .. } => vec![&**iter, &**body],
        ExprKind::Record(fields) => fields.iter().map(|(_, x)| x).collect(),
        ExprKind::RecordUpdate { base, fields } => std::iter::once(&**base).chain(fields.iter().map(|(_, x)| x)).collect(),
        ExprKind::Field { base, .. } | ExprKind::TupleItem { base, .. } => vec![&**base],
        ExprKind::Neg(x) | ExprKind::Not(x) => vec![&**x],
        ExprKind::Binary { lhs, rhs, .. } => vec![&**lhs, &**rhs],
        ExprKind::If { cond, then, els } => vec![&**cond, &**then, &**els],
        ExprKind::While { cond, body } => vec![&**cond, &**body],
        ExprKind::Block { stmts, tail } => {
            let mut out: Vec<&Expr> = stmts.iter().flat_map(stmt_exprs).collect();
            out.extend(tail.iter().map(|t| &**t));
            out
        }
        ExprKind::Try { operand, .. } => vec![&**operand],
        ExprKind::Assert { cond, .. } => vec![&**cond],
        ExprKind::JsonDecode { arg, .. } => vec![&**arg],
        ExprKind::Match { scrutinee, arms } => {
            let mut out = vec![&**scrutinee];
            for Arm { guard, body, .. } in arms {
                out.extend(guard.iter());
                out.push(body);
            }
            out
        }
        ExprKind::Element { props, children, .. } => {
            let mut out: Vec<&Expr> = props.iter().map(|(_, x)| x).collect();
            out.extend(children.iter().flat_map(child_exprs));
            out
        }
        ExprKind::Children(children) => children.iter().flat_map(child_exprs).collect(),
        ExprKind::NewState { value, .. } => vec![&**value],
        ExprKind::NewDerived { thunk, .. } => vec![&**thunk],
        _ => Vec::new(),
    }
}

pub(crate) fn stmt_exprs(s: &Stmt) -> Vec<&Expr> {
    match s {
        Stmt::Let { value, .. } | Stmt::Assign { value, .. } | Stmt::WriteState { value, .. } | Stmt::Update { value, .. } => {
            vec![value]
        }
        Stmt::Expr(e) | Stmt::Return(e) => vec![e],
        Stmt::Break | Stmt::Continue => Vec::new(),
    }
}

fn child_exprs(c: &Child) -> Vec<&Expr> {
    match c {
        Child::One(e) => vec![&**e],
        Child::Select { select, branches } => std::iter::once(&**select).chain(branches).collect(),
        Child::Each { items, key, body, .. } => vec![&**items, &**key, &**body],
    }
}
