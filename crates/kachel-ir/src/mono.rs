//! Monomorphization (ADR 0044, Part A): the typed IR of a program becomes one copy of each function per concrete type
//! arguments, the instances. Every type and row variable of an instance's function is replaced by a concrete type, so
//! every operator and native call of the body has concrete types, and the JIT compiles each instance on its own.
//!
//! An instance is a function (or a lambda) of the program with a substitution `σ` of its variables: the variables of its
//! type and of its body, in ascending id order, which is also the order of `Instance::type_args`. A call of a function
//! item gets the instance that the callee's type, matched against the concrete type at the call site, gives (as the
//! interpreter does, `kachel_rt::subst`). A lambda is an instance of its creating instance's substitution. A variable
//! that no match binds is `unit`, as in the interpreter.

use crate::{
    Arm, Child, Component, ElementKind, EnumDef, Expr, ExprKind, FnId, Function, Native, Program, Stmt, StrPart, Ty,
};
use kachel_diag::Span;
use kachel_rt::subst::{self, Subst};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

/// The deepest nesting of a type argument. A polymorphic recursion whose types grow at each call would make infinitely
/// many instances; past this depth the program is refused instead (`Refused`).
const MAX_TYPE_DEPTH: usize = 32;

/// A program that monomorphization refuses (see `RefusalKind`). `function` is the function called, or the local function
/// made, and `file` and `span` the call, or the lambda.
#[derive(Debug, Clone)]
pub struct Refused {
    pub kind: RefusalKind,
    pub function: String,
    pub file: String,
    pub span: Span,
}

/// Why monomorphization refuses a program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalKind {
    /// A call whose type arguments nest deeper than `MAX_TYPE_DEPTH`: a polymorphic recursion that grows its types.
    PolymorphicRecursion,
    /// A let-polymorphic local (a `let` whose value has variables of its own, used at several types) that a lambda
    /// captures. Its copies per use type are made in the creating frame, and a capture cannot tell them apart yet.
    PolymorphicLocal,
    /// A dynamic function (ADR 0050) used as a value, as a component or as a root: it has no instance, and the JIT has no
    /// way to call the interpreter from such a use yet.
    DynamicUse,
}

/// One instance: a function or lambda of the program with concrete types.
#[derive(Debug, Clone)]
pub struct Instance {
    /// The function of the program this is an instance of: its index in `Program::functions`.
    pub function: FnId,
    /// The name as dumps show it: `name[t1, t2]`, or `name` when the function has no type variables.
    pub name: String,
    /// The type of each variable of the function, in ascending variable order (the order of `name`).
    pub type_args: Vec<Ty>,
    /// The function with its concrete types: its type and the types of its body are concrete. Its name, file, parameters,
    /// slots and captures are the function's.
    pub func: Function,
}

/// Added to the mono index of a component instance that a compiled program names in an element
/// (`ElementKind::ComponentInstance`). The interpreter names its instances by their interned id (`kachel_rt::subst`), which
/// is small; an index at or above this base is a compiled one, so the two never collide after a change (#277).
pub const MONO_COMPONENT_BASE: usize = 1 << 40;

/// The monomorphized program: the instances reached from the initializers and the entries given to `monomorphize`.
#[derive(Debug, Clone)]
pub struct MonoProgram {
    /// Every instance, in the order they were made (the ids of `ExprKind::Instance` and `LambdaInstance`).
    pub instances: Vec<Instance>,
    /// The number of top-level `let` globals.
    pub global_count: usize,
    /// The initializers that run, in order: (global index, instance). A source (ADR 0027) has none, and neither has an
    /// embedded let that no made body reads (see `monomorphize`).
    pub inits: Vec<(usize, usize)>,
    /// The entries given to `monomorphize`, in order: (function, instance). An entry has no parameters.
    pub entries: Vec<(FnId, usize)>,
    /// The components of the program without type variables: (name, instance of the component's function). A generic
    /// component has no entry here (70-D): its instances are the use sites' (`component_instances`).
    pub components: Vec<(String, usize)>,
    /// Every instance of a component's function: the ones the use sites make (`ElementKind::ComponentInstance`) and the
    /// ones of `components`, in the order they were made. A session calls these by instance.
    pub component_instances: Vec<usize>,
    /// The top-level lets that are sources (ADR 0027): a read of the global is a read of the source.
    pub sources: Vec<(usize, Native)>,
    /// The enums of the program, as `Program::enums` (a variant expression names one by its index here).
    pub enums: Vec<EnumDef>,
    /// Set when the program has a polymorphic recursion that grows its types (see `Refused`). Its instances are not
    /// complete: a compiler must not use the program.
    pub refused: Option<Refused>,
    /// The first call that grows a type in a dynamic component (ADR 0050): the polymorphic recursion the program has, if
    /// it has one. The JIT runs the program with the dynamic functions on the interpreter (ADR 0050, Amendment); a test
    /// may refuse it instead (`kachel_jit`, `KACHEL_JIT_REFUSE_POLYMORPHIC_RECURSION`).
    pub polymorphic_recursion: Option<Refused>,
    /// The program the instances were made from, when it has dynamic functions: a call of one (`ExprKind::InterpCall`)
    /// runs on it. `None` otherwise, so that a program is copied only for them.
    pub program: Option<Arc<Program>>,
}

impl MonoProgram {
    /// The instance of the entry `function`, if `function` was given to `monomorphize`.
    pub fn entry(&self, function: FnId) -> Option<usize> {
        self.entries.iter().find(|(f, _)| *f == function).map(|(_, instance)| *instance)
    }

    /// The native read of the source that global `global` is, if it is one (see `Program::source_of`).
    pub fn source_of(&self, global: usize) -> Option<Native> {
        self.sources.iter().find(|(g, _)| *g == global).map(|(_, native)| *native)
    }
}

/// Monomorphizes what is reached from the initializers (without the sources), the components and `entries`.
pub fn monomorphize(program: &Program, entries: &[FnId]) -> MonoProgram {
    let typed: Vec<(FnId, Option<Ty>)> = entries.iter().map(|function| (*function, None)).collect();
    monomorphize_from(program, &typed, true, dynamic_functions(program), false)
}

/// As `monomorphize`, but every initializer of an embedded let (`std/` and `kachel/`) is made, whether a made body reads its
/// global or not. The interpreter runs every initializer, so the compiled code of a running shell (ADR 0110, #277) has the
/// closures of those lambdas too, and the globals keep the same layout.
pub fn monomorphize_all_lets(program: &Program, entries: &[FnId]) -> MonoProgram {
    let typed: Vec<(FnId, Option<Ty>)> = entries.iter().map(|function| (*function, None)).collect();
    monomorphize_from(program, &typed, true, dynamic_functions(program), true)
}

/// The type arguments that mono keys the instance of `function` under the substitution `s` with (`Instance::type_args`): the
/// same rule as the keys of `monomorphize`, the variables of the function closed, in ascending order. The JIT uses it to
/// match an interpreter instance with a compiled one (ADR 0110, #277).
pub fn closed_type_args(program: &Program, function: FnId, s: &Subst) -> Vec<Ty> {
    let vars = Vars::of(program, function);
    let own = vars.props.iter().map(|var| (*var, s.get(var)));
    let inner = vars.body.iter().filter_map(|var| Some((*var, Some(s.get(var)?))));
    let closed: Subst =
        own.chain(inner).map(|(var, t)| (var, t.map_or(Ty::Unit, |t| subst::close(t, &Subst::new())))).collect();
    closed.values().cloned().collect()
}

/// Monomorphizes what one shader function reaches, at the type `callee` of its call (its type variables are matched
/// against it, see `item_match`), so that a generic one has an instance per call type. No component is made, and an
/// initializer only when a made body reads its global: a shader does not pay for the rest of the program (#198).
/// `dynamic` are the dynamic functions of the program, the same for each of its shaders.
pub(crate) fn monomorphize_shader(program: &Program, function: FnId, callee: &Ty, dynamic: Dynamic) -> MonoProgram {
    monomorphize_from(program, &[(function, Some(callee.clone()))], false, dynamic, false)
}

/// The shared part: `whole` asks for the initializers and the components too, whether an entry reaches them or not.
fn monomorphize_from(
    program: &Program,
    entries: &[(FnId, Option<Ty>)],
    whole: bool,
    (dynamic, polymorphic_recursion): Dynamic,
    all_lets: bool,
) -> MonoProgram {
    let _sharing = crate::shared_ty::Sharing::start();
    let read_globals = globals_of_dynamic(program, &dynamic);
    let copied = (!dynamic.is_empty()).then(|| Arc::new(program.clone()));
    let mut mono = Mono {
        program,
        instances: Vec::new(),
        substs: Vec::new(),
        keys: HashMap::new(),
        vars: HashMap::new(),
        queue: Vec::new(),
        dynamic,
        read_globals,
        refused: None,
        file: String::new(),
        outer: BTreeSet::new(),
        renames: HashMap::new(),
        next_slot: 0,
    };
    let root = |mono: &mut Mono, function: FnId, callee: Option<&Ty>| {
        let s = callee.map_or_else(Subst::new, |t| mono.item_match(function, t));
        mono.instance(function, &s, program.functions[function].body.span)
    };
    // The initializers that are not sources, in order. An embedded let (see `is_embedded_let`) is made only when a made
    // body reads its global, so a program that does not use it pays nothing for it. For a shader every let is made so.
    let on_read = |function: FnId| !whole || (is_embedded_let(program, function) && !all_lets);
    let lets: Vec<(usize, FnId)> =
        program.inits.iter().filter(|(global, _)| program.source_of(*global).is_none()).copied().collect();
    let mut made: Vec<Option<usize>> =
        lets.iter().map(|(_, function)| (!on_read(*function)).then(|| root(&mut mono, *function, None))).collect();
    // A generic component has no instance of its own: each use site makes the instance its props select (70-D).
    let entries = entries
        .iter()
        .filter(|(function, _)| !is_generic_component(program, *function))
        .map(|(function, callee)| (*function, root(&mut mono, *function, callee.as_ref())))
        .collect();
    let components = program
        .components
        .iter()
        .filter(|component| whole && !is_generic_component(program, component.function))
        .map(|component| (component.name.clone(), root(&mut mono, component.function, None)))
        .collect();
    // Make the bodies, then the embedded initializers of the globals they read, until no new one is read.
    loop {
        mono.drain();
        let mut made_more = false;
        for (slot, (global, function)) in made.iter_mut().zip(&lets) {
            if slot.is_none() && on_read(*function) && mono.read_globals.contains(global) {
                *slot = Some(root(&mut mono, *function, None));
                made_more = true;
            }
        }
        if !made_more {
            break;
        }
    }
    let inits = lets
        .iter()
        .zip(made)
        .filter_map(|((global, _), instance)| instance.map(|instance| (*global, instance)))
        .collect();
    let component_instances = (0..mono.instances.len())
        .filter(|&id| program.components.iter().any(|c| c.function == mono.instances[id].function))
        .collect();
    MonoProgram {
        instances: mono.instances,
        global_count: program.global_count,
        inits,
        entries,
        components,
        component_instances,
        sources: program.sources.clone(),
        enums: program.enums.clone(),
        refused: mono.refused,
        polymorphic_recursion,
        program: copied,
    }
}

/// Whether the initializer `function` is the top-level let of an embedded standard package. The name of such a let starts
/// with the path of its package (`kachel/palette.slate_800`, `std/str.…`); see `load.rs`, which embeds these paths.
fn is_embedded_let(program: &Program, function: FnId) -> bool {
    let name = &program.functions[function].name;
    name.starts_with("std/") || name.starts_with("kachel/")
}

/// The globals that the functions reached from the dynamic ones read. The interpreter runs a dynamic function on the whole
/// program, and mono makes no instance of it, so its reads are taken syntactically: every function it names (a call, a
/// use as a value, a lambda it creates, an interpreted call) is followed, and each global read in those bodies counts.
fn globals_of_dynamic(program: &Program, dynamic: &BTreeSet<FnId>) -> BTreeSet<usize> {
    let mut globals = BTreeSet::new();
    let mut seen: BTreeSet<FnId> = dynamic.clone();
    let mut todo: Vec<FnId> = dynamic.iter().copied().collect();
    while let Some(function) = todo.pop() {
        let mut stack: Vec<&Expr> = vec![&program.functions[function].body];
        while let Some(e) = stack.pop() {
            match &e.kind {
                ExprKind::Global(global) => {
                    globals.insert(*global);
                }
                ExprKind::Function(callee)
                | ExprKind::Lambda { func: callee, .. }
                | ExprKind::InterpCall { function: callee, .. }
                    if seen.insert(*callee) =>
                {
                    todo.push(*callee);
                }
                _ => {}
            }
            stack.extend(children(e));
        }
    }
    globals
}

/// The dynamic functions of a program, and the first call that grows a type in one of them (see `dynamic_functions`).
pub(crate) type Dynamic = (BTreeSet<FnId>, Option<Refused>);

/// The dynamic components of `program` (ADR 0050, point 1), and the first call that grows a type in one of them. The
/// functions of a strongly connected component of the call graph that has a call whose type arguments grow, that is one
/// that nests a variable of the caller in a type argument (`(a, int)` for `a`), are dynamic: such a cycle may make
/// infinitely many instances. A renaming of the caller's variables, a concrete type argument, or a type argument that is a
/// bare variable does not grow, so the functions of such cycles are monomorphized as before. A lambda created in a dynamic
/// component is dynamic too (it is an instance of its creator). A dynamic function runs on the interpreter (ADR 0050,
/// Amendment): mono makes no instance of it.
pub(crate) fn dynamic_functions(program: &Program) -> Dynamic {
    // Each body is read once; a lambda counts for the functions that create it too, however deep it is in them.
    let items: Vec<Vec<Item>> = program
        .functions
        .iter()
        .map(|function| {
            let mut out = Vec::new();
            body_items(program, &function.body, &mut out);
            out
        })
        .collect();
    let edges: Vec<Vec<Edge>> = items
        .iter()
        .map(|own| {
            let mut out = Vec::new();
            call_edges(&items, own, &mut out);
            out
        })
        .collect();
    let component = strongly_connected(&edges);
    let mut growing = BTreeSet::new();
    let mut first = None;
    for (from, targets) in edges.iter().enumerate() {
        for (to, grows, span) in targets {
            if *grows && component[from] == component[*to] {
                growing.insert(component[from]);
                if first.is_none() {
                    first = Some(Refused {
                        kind: RefusalKind::PolymorphicRecursion,
                        function: program.functions[*to].name.clone(),
                        file: program.functions[from].file.clone(),
                        span: *span,
                    });
                }
            }
        }
    }
    let mut dynamic: BTreeSet<FnId> =
        (0..program.functions.len()).filter(|f| growing.contains(&component[*f])).collect();
    // A lambda is not called by its creator, so it is in no component: it is dynamic with its creator (the lambdas of a
    // dynamic function, transitively).
    let mut stack: Vec<FnId> = dynamic.iter().copied().collect();
    while let Some(f) = stack.pop() {
        let mut lambdas = Vec::new();
        lambdas_in(program, &program.functions[f].body, &mut lambdas);
        for lambda in lambdas {
            if dynamic.insert(lambda) {
                stack.push(lambda);
            }
        }
    }
    (dynamic, first)
}

/// A use of a function item: (callee, whether it grows a type variable of the caller, the span of the item).
type Edge = (FnId, bool, Span);

/// What the calls of a body are collected from, in its order.
enum Item {
    Edge(Edge),
    /// A lambda the body creates: its calls count here.
    Lambda(FnId),
}

/// The calls of function items, the item values and the lambdas in `e`, without the bodies of the lambdas. A call of a
/// lambda or a closure is no edge: it is not a function item.
fn body_items(program: &Program, e: &Expr, out: &mut Vec<Item>) {
    match &e.kind {
        ExprKind::Function(callee) => out.push(Item::Edge((*callee, grows(program, *callee, &e.ty), e.span))),
        ExprKind::Lambda { func, .. } => out.push(Item::Lambda(*func)),
        _ => {}
    }
    for child in children(e) {
        body_items(program, child, out);
    }
}

/// The edges of `own`, with those of the lambdas in it in their places.
fn call_edges(items: &[Vec<Item>], own: &[Item], out: &mut Vec<Edge>) {
    for item in own {
        match item {
            Item::Edge(edge) => out.push(*edge),
            Item::Lambda(func) => call_edges(items, &items[*func], out),
        }
    }
}

/// The lambdas created in `e`, and in the lambdas it creates (not the lambdas those call).
fn lambdas_in(program: &Program, e: &Expr, out: &mut Vec<FnId>) {
    if let ExprKind::Lambda { func, .. } = &e.kind {
        out.push(*func);
        lambdas_in(program, &program.functions[*func].body, out);
    }
    for child in children(e) {
        lambdas_in(program, child, out);
    }
}

/// Whether the use of function `callee` at type `ty` (its type as the caller's body shows it) nests a type variable in a
/// type argument: a type argument with a variable that is not itself a bare variable.
fn grows(program: &Program, callee: FnId, ty: &Ty) -> bool {
    // Without a variable in the use there is none in a type argument: that is most uses.
    if !matches!(ty, Ty::Fn(..)) || !subst::has_var(ty) {
        return false;
    }
    let mut s = Subst::new();
    if !subst::matches(&program.functions[callee].ty, ty, &mut s) {
        return false;
    }
    s.values().any(|t| !matches!(t, Ty::Var(_)) && subst::has_var(t))
}

/// The strongly connected components of the graph `edges` (Tarjan), as the index of each node's component.
fn strongly_connected(edges: &[Vec<Edge>]) -> Vec<usize> {
    struct Tarjan<'g> {
        edges: &'g [Vec<Edge>],
        index: Vec<Option<usize>>,
        low: Vec<usize>,
        on_stack: Vec<bool>,
        stack: Vec<usize>,
        component: Vec<usize>,
        next: usize,
        components: usize,
    }
    impl Tarjan<'_> {
        fn visit(&mut self, v: usize) {
            self.index[v] = Some(self.next);
            self.low[v] = self.next;
            self.next += 1;
            self.stack.push(v);
            self.on_stack[v] = true;
            for i in 0..self.edges[v].len() {
                let w = self.edges[v][i].0;
                match self.index[w] {
                    None => {
                        self.visit(w);
                        self.low[v] = self.low[v].min(self.low[w]);
                    }
                    Some(index) if self.on_stack[w] => self.low[v] = self.low[v].min(index),
                    Some(_) => {}
                }
            }
            if Some(self.low[v]) == self.index[v] {
                while let Some(w) = self.stack.pop() {
                    self.on_stack[w] = false;
                    self.component[w] = self.components;
                    if w == v {
                        break;
                    }
                }
                self.components += 1;
            }
        }
    }
    let n = edges.len();
    let mut t = Tarjan {
        edges,
        index: vec![None; n],
        low: vec![0; n],
        on_stack: vec![false; n],
        stack: Vec::new(),
        component: vec![0; n],
        next: 0,
        components: 0,
    };
    for v in 0..n {
        if t.index[v].is_none() {
            t.visit(v);
        }
    }
    t.component
}

/// Whether `function` is a component with type variables in its props record (SPEC 6.2): it has no instance until a use
/// site gives its variables (70-D).
pub(crate) fn is_generic_component(program: &Program, function: FnId) -> bool {
    component_at(program, function).is_some() && !props_vars(program, function).is_empty()
}

/// The type of a prop value at a use site: a prop is a closure of no parameters, so its type is the closure's result.
fn prop_value_ty(ty: &Ty) -> Ty {
    match ty {
        Ty::Fn(params, ret) if params.is_empty() => (**ret).clone(),
        other => other.clone(),
    }
}

/// The substitution of a use of component `function` with props of the concrete types `props` (70-D). The variables of the
/// component's props record are matched against the types of the props the use sets; a prop left out takes its default, and the
/// variables only that default has are not bound. The interpreter calls a component with the same substitution.
pub(crate) fn component_subst<'a>(
    program: &Program,
    function: FnId,
    props: impl Iterator<Item = (&'a str, &'a Ty)>,
) -> Subst {
    let component = component_at(program, function).expect("a use of a component names a component");
    let site: Vec<(String, Ty)> = props.map(|(label, ty)| (label.to_string(), prop_value_ty(ty))).collect();
    let set = component.props.iter().filter(|prop| site.iter().any(|(label, _)| **label == *prop.name));
    let pattern = Ty::Record(set.map(|prop| (prop.name.to_string(), prop.ty.clone())).collect(), None);
    let mut s = Subst::new();
    let matched = subst::matches(&pattern, &Ty::Record(site, None), &mut s);
    debug_assert!(matched, "the props of a use of `{}` match its props (sema)", component.name);
    s
}

/// The state of one monomorphization.
struct Mono<'p> {
    program: &'p Program,
    instances: Vec<Instance>,
    /// The substitution of each instance over the variables of its function (see `Vars`).
    substs: Vec<Subst>,
    /// The instance of each (function, type arguments) pair.
    keys: HashMap<(FnId, Vec<Ty>), usize>,
    /// The variables of each function met so far: a function has many uses, and its body is read once for them.
    vars: HashMap<FnId, Vars>,
    /// The instances whose bodies are not made yet.
    queue: Vec<usize>,
    /// The functions that are dynamic components: they run on the interpreter, so they have no instance (ADR 0050).
    dynamic: BTreeSet<FnId>,
    /// The globals that a made body reads (see `map_children`): an embedded let is made only when its global is read.
    read_globals: BTreeSet<usize>,
    /// The first use that makes an instance the JIT cannot run (see `Refused`).
    refused: Option<Refused>,
    /// The file of the instance whose body is being made, for `Refused`.
    file: String,
    /// The variables of the type of the function whose body is being made (see `split_let`).
    outer: BTreeSet<u32>,
    /// The copies of the let-polymorphic locals of the body being made: per slot, the slot of each use type.
    renames: HashMap<usize, Vec<(Ty, usize)>>,
    /// The next free slot of the body being made: its own slots, then the copies made for it.
    next_slot: usize,
}

impl<'p> Mono<'p> {
    /// The instance of function `function` under `s`, called at `at`. A variable of the function that `s` does not bind is
    /// `unit`. A type argument deeper than `MAX_TYPE_DEPTH` refuses the program (see `Refused`); the instance is then a
    /// placeholder, and no further instance is made for it. A dynamic function has no instance (ADR 0050, Amendment): its
    /// use as a component or a root is refused, and its calls are `ExprKind::InterpCall` (see `rewrite`).
    fn instance(&mut self, function: FnId, s: &Subst, at: Span) -> usize {
        let program = self.program;
        if self.dynamic.contains(&function) {
            self.refuse(RefusalKind::DynamicUse, program.functions[function].name.clone(), at);
            return 0;
        }
        let subst = self.closed_subst(function, s);
        let type_args: Vec<Ty> = subst.values().cloned().collect();
        if let Some(id) = self.keys.get(&(function, type_args.clone())) {
            return *id;
        }
        if type_args.iter().any(|t| ty_depth(t) > MAX_TYPE_DEPTH) {
            self.refuse(RefusalKind::PolymorphicRecursion, program.functions[function].name.clone(), at);
            return 0;
        }
        let func = &program.functions[function];
        let name = if type_args.is_empty() {
            func.name.clone()
        } else {
            let args: Vec<String> = type_args.iter().map(|t| t.to_string()).collect();
            format!("{}[{}]", func.name, args.join(", "))
        };
        let id = self.instances.len();
        // The body is made by `drain`; a copy of the program's would be thrown away.
        let func = Function {
            name: func.name.clone(),
            file: func.file.clone(),
            ty: Ty::Unit,
            params: func.params,
            slots: func.slots,
            captures: func.captures.clone(),
            capture_tys: Vec::new(),
            body: Expr { ty: Ty::Unit.into(), span: func.body.span, kind: ExprKind::Unit },
        };
        self.instances.push(Instance { function, name, type_args: type_args.clone(), func });
        self.substs.push(subst);
        self.keys.insert((function, type_args), id);
        self.queue.push(id);
        id
    }

    /// The substitution of the variables of `function` that an instance under `s` has: each variable's closed type, and
    /// `unit` for a variable that `s` does not bind (see `instance`).
    fn closed_subst(&mut self, function: FnId, s: &Subst) -> Subst {
        let program = self.program;
        let vars = self.vars.entry(function).or_insert_with(|| Vars::of(program, function));
        let own = vars.props.iter().map(|var| (*var, s.get(var)));
        let inner = vars.body.iter().filter_map(|var| Some((*var, Some(s.get(var)?))));
        own.chain(inner).map(|(var, t)| (var, t.map_or(Ty::Unit, |t| subst::close(t, &Subst::new())))).collect()
    }

    /// The substitution that matches the function item `function` (its type, one-way) against the concrete type `callee_ty`
    /// (or of the item used as a value of it). A non-function type binds nothing.
    fn item_match(&self, function: FnId, callee_ty: &Ty) -> Subst {
        let generic = &self.program.functions[function].ty;
        let mut s = Subst::new();
        if matches!(generic, Ty::Fn(..)) && matches!(callee_ty, Ty::Fn(..)) {
            let matched = subst::matches(generic, callee_ty, &mut s);
            debug_assert!(matched, "the callee's type matches the type of its function");
        }
        s
    }

    /// Makes the bodies of the queued instances, until there are none left. Bodies make new instances, so this loops.
    fn drain(&mut self) {
        let program = self.program;
        while let Some(id) = self.queue.pop() {
            let function = self.instances[id].function;
            let s = self.substs[id].clone();
            let func = &program.functions[function];
            self.file = func.file.clone();
            self.outer = BTreeSet::new();
            ty_vars(&func.ty, &mut self.outer);
            self.renames.clear();
            self.next_slot = func.slots;
            let body = self.rewrite(&func.body, &s);
            self.instances[id].func.ty = subst::close(&func.ty, &s);
            self.instances[id].func.capture_tys = func.capture_tys.iter().map(|t| subst::close(t, &s)).collect();
            self.instances[id].func.body = body;
            self.instances[id].func.slots = self.next_slot;
        }
    }

    /// The statements of a block under `s`. A `let` whose value is pure and has variables of its own (sema generalises
    /// it, SPEC 6.2) is split into one copy per type its local is read at (see `split_let`).
    fn block(&mut self, stmts: &[Stmt], tail: Option<&Expr>, s: &Subst) -> ExprKind {
        let mut out = Vec::with_capacity(stmts.len());
        for (i, st) in stmts.iter().enumerate() {
            let split = match st {
                Stmt::Let { slot, value } => self.split_let(*slot, value, &stmts[i + 1..], tail, s),
                _ => None,
            };
            match (st, split) {
                (Stmt::Let { value, .. }, Some(copies)) => {
                    for (copy_slot, copy_s) in copies {
                        out.push(Stmt::Let { slot: copy_slot, value: self.rewrite(value, &copy_s) });
                    }
                }
                _ => out.push(self.stmt(st, s)),
            }
        }
        ExprKind::Block { stmts: out, tail: tail.map(|t| self.boxed(t, s)) }
    }

    /// Splits the `let` of `slot` (value `value`, read by `rest` and `tail`) into one copy per concrete type the local is
    /// read at, when its value has variables that the `let` generalises (none of the enclosing function's). Each copy is
    /// the value under a substitution that binds those variables to the use's type. A copy gets a slot of its own, except
    /// for a single copy, which keeps the slot. The reads of `slot` are renamed to the copy of their type (`renames`).
    /// Returns the copies (slot, substitution), or `None` when the `let` is not split.
    fn split_let(
        &mut self,
        slot: usize,
        value: &Expr,
        rest: &[Stmt],
        tail: Option<&Expr>,
        s: &Subst,
    ) -> Option<Vec<(usize, Subst)>> {
        if !pure_value(value) {
            return None;
        }
        let mut generalised = BTreeSet::new();
        ty_vars(&value.ty, &mut generalised);
        generalised.retain(|v| !self.outer.contains(v));
        if generalised.is_empty() {
            return None;
        }
        let mut uses = Vec::new();
        let mut captured = false;
        for e in rest.iter().flat_map(stmt_exprs).chain(tail) {
            collect_uses(e, slot, s, &mut uses, &mut captured);
        }
        let name = match &value.kind {
            ExprKind::Lambda { func, .. } => self.program.functions[*func].name.clone(),
            _ => "a local".to_string(),
        };
        if captured {
            self.refuse(RefusalKind::PolymorphicLocal, name, value.span);
            return None;
        }
        if uses.is_empty() {
            return None;
        }
        let base: Subst = s.iter().filter(|(v, _)| !generalised.contains(v)).map(|(v, t)| (*v, t.clone())).collect();
        let pattern = subst::apply(&value.ty, &base);
        let mut copies = Vec::with_capacity(uses.len());
        for ty in &uses {
            let mut bound = Subst::new();
            if !subst::matches(&pattern, ty, &mut bound) {
                self.refuse(RefusalKind::PolymorphicLocal, name, value.span);
                return None;
            }
            let mut copy = base.clone();
            copy.extend(bound);
            copies.push(copy);
        }
        let slots: Vec<usize> =
            if copies.len() == 1 { vec![slot] } else { copies.iter().map(|_| self.fresh_slot()).collect() };
        self.renames.insert(slot, uses.into_iter().zip(slots.iter().copied()).collect());
        Some(slots.into_iter().zip(copies).collect())
    }

    /// A slot of the body being made that no other binding uses.
    fn fresh_slot(&mut self) -> usize {
        let slot = self.next_slot;
        self.next_slot += 1;
        slot
    }

    /// The read of `slot` at type `ty`: the copy of the `let` that has that type (see `split_let`).
    fn local(&self, slot: usize, ty: &Ty) -> ExprKind {
        let copy = self.renames.get(&slot).and_then(|copies| copies.iter().find(|(t, _)| t == ty)).map(|(_, s)| *s);
        ExprKind::Local(copy.unwrap_or(slot))
    }

    /// Records a refusal (the first one is kept, see `Refused`).
    fn refuse(&mut self, kind: RefusalKind, function: String, span: Span) {
        if self.refused.is_none() {
            self.refused = Some(Refused { kind, function, file: self.file.clone(), span });
        }
    }

    /// The expression `e` under `s`: its type is concrete, and each function, lambda and call of a function item refers
    /// to its instance.
    fn rewrite(&mut self, e: &Expr, s: &Subst) -> Expr {
        let ty = subst::close(&e.ty, s);
        let kind = match &e.kind {
            ExprKind::Local(slot) => self.local(*slot, &ty),
            ExprKind::Block { stmts, tail } => self.block(stmts, tail.as_deref(), s),
            // A dynamic function used as a value has no instance to be one (ADR 0050): the JIT refuses the program.
            ExprKind::Function(function) if self.dynamic.contains(function) => {
                self.refuse(RefusalKind::DynamicUse, self.program.functions[*function].name.clone(), e.span);
                ExprKind::Unit
            }
            ExprKind::Function(function) => {
                ExprKind::Instance(self.instance(*function, &self.item_match(*function, &ty), e.span))
            }
            ExprKind::Lambda { func, captures } => {
                ExprKind::LambdaInstance { instance: self.instance(*func, s, e.span), captures: captures.clone() }
            }
            // A call of a dynamic function runs on the interpreter with the substitution the call makes (ADR 0050).
            ExprKind::Call { callee, args, tail } if matches!(&callee.kind, ExprKind::Function(f) if self.dynamic.contains(f)) =>
            {
                let ExprKind::Function(function) = &callee.kind else {
                    unreachable!("the guard names a function item")
                };
                let callee_ty = subst::close(&callee.ty, s);
                let subst = self.closed_subst(*function, &self.item_match(*function, &callee_ty));
                let args = args.iter().map(|a| self.rewrite(a, s)).collect();
                ExprKind::InterpCall { function: *function, subst, args, tail: *tail }
            }
            ExprKind::Call { callee, args, tail } => {
                let callee = match &callee.kind {
                    ExprKind::Function(function) => {
                        let callee_ty = subst::close(&callee.ty, s);
                        Expr {
                            kind: ExprKind::Instance(self.instance(
                                *function,
                                &self.item_match(*function, &callee_ty),
                                callee.span,
                            )),
                            ty: callee_ty.into(),
                            span: callee.span,
                        }
                    }
                    _ => self.rewrite(callee, s),
                };
                let args = args.iter().map(|a| self.rewrite(a, s)).collect();
                ExprKind::Call { callee: Box::new(callee), args, tail: *tail }
            }
            ExprKind::Element { kind: ElementKind::Component(function), props, children } => {
                // A component use is a call: its props select the instance (70-D).
                let props = self.fields(props, s);
                let instance = self.component_instance(*function, &props, e.span);
                ExprKind::Element {
                    kind: ElementKind::ComponentInstance {
                        function: *function,
                        instance: MONO_COMPONENT_BASE + instance,
                    },
                    props,
                    children: children.iter().map(|c| self.child(c, s)).collect(),
                }
            }
            other => self.map_children(other, &e.ty, &ty, s),
        };
        Expr { ty: ty.into(), span: e.span, kind }
    }

    /// The instance of component `function` used with `props` (already rewritten, so their types are concrete).
    fn component_instance(&mut self, function: FnId, props: &[(Arc<str>, Expr)], at: Span) -> usize {
        let s = component_subst(self.program, function, props.iter().map(|(label, x)| (&**label, &*x.ty)));
        self.instance(function, &s, at)
    }

    /// `kind` with its child expressions rewritten. Every kind that holds no function or lambda is copied as it is.
    fn map_children(&mut self, kind: &ExprKind, ret: &Ty, concrete_ret: &Ty, s: &Subst) -> ExprKind {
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
            | K::Builtin(_)
            | K::Signal(_)
            | K::Instance(_)
            | K::LambdaInstance { .. } => kind.clone(),
            K::Global(global) => {
                self.read_globals.insert(*global);
                kind.clone()
            }
            K::Function(_) | K::Lambda { .. } | K::Call { .. } | K::InterpCall { .. } => {
                unreachable!("rewrite handles functions, lambdas and calls")
            }
            K::Str(parts) => K::Str(
                parts
                    .iter()
                    .map(|p| match p {
                        StrPart::Text(text) => StrPart::Text(text.clone()),
                        StrPart::Expr(x) => StrPart::Expr(self.rewrite(x, s)),
                    })
                    .collect(),
            ),
            K::Native { native, args, .. } => {
                // The type arguments are solved from the generic argument types of the intrinsic's wrapper, against the
                // concrete ones (ADR 0047): the interpreter does the same from its frame.
                let generic: Vec<Ty> = args.iter().map(|a| a.ty.to_ty()).collect();
                let args = self.all(args, s);
                let concrete: Vec<Ty> = args.iter().map(|a| a.ty.to_ty()).collect();
                let tys = crate::native_type_tys(&generic, ret, &concrete, concrete_ret);
                K::Native { native: *native, args, tys }
            }
            K::Tuple(items) => K::Tuple(self.all(items, s)),
            K::Array(items) => K::Array(self.all(items, s)),
            K::Vector { args } => K::Vector { args: self.all(args, s) },
            K::Index { base, index } => K::Index { base: self.boxed(base, s), index: self.boxed(index, s) },
            K::For { pat, iter, body } => {
                K::For { pat: pat.clone(), iter: self.boxed(iter, s), body: self.boxed(body, s) }
            }
            K::Record(fields) => K::Record(self.fields(fields, s)),
            K::RecordUpdate { base, fields } => {
                K::RecordUpdate { base: self.boxed(base, s), fields: self.fields(fields, s) }
            }
            K::Field { base, label } => K::Field { base: self.boxed(base, s), label: label.clone() },
            K::TupleItem { base, index } => K::TupleItem { base: self.boxed(base, s), index: *index },
            K::Neg(x) => K::Neg(self.boxed(x, s)),
            K::Not(x) => K::Not(self.boxed(x, s)),
            K::Binary { op, lhs, rhs } => K::Binary { op: *op, lhs: self.boxed(lhs, s), rhs: self.boxed(rhs, s) },
            K::If { cond, then, els } => {
                K::If { cond: self.boxed(cond, s), then: self.boxed(then, s), els: self.boxed(els, s) }
            }
            K::While { cond, body } => K::While { cond: self.boxed(cond, s), body: self.boxed(body, s) },
            K::Block { stmts, tail } => self.block(stmts, tail.as_deref(), s),
            K::Variant { enum_id, tag, args } => K::Variant { enum_id: *enum_id, tag: *tag, args: self.all(args, s) },
            K::Try { operand, ok_tag } => K::Try { operand: self.boxed(operand, s), ok_tag: *ok_tag },
            K::Assert { cond, text } => K::Assert { cond: self.boxed(cond, s), text: text.clone() },
            // A decode whose type has variables gets the schema of its instance's type (ADR 0124): the `Result` of the
            // expression, closed, gives the decoded type.
            K::JsonDecode { schema, arg } => {
                let schema = match schema {
                    Some(schema) => schema.clone(),
                    None => {
                        let Ty::Enum { args, .. } = concrete_ret else {
                            unreachable!("json.decode has the type Result[a, string]")
                        };
                        crate::json::schema_of(self.program, &args[0])
                    }
                };
                K::JsonDecode { schema: Some(schema), arg: self.boxed(arg, s) }
            }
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
                kind: *kind,
                props: self.fields(props, s),
                children: children.iter().map(|c| self.child(c, s)).collect(),
            },
            K::Children(children) => K::Children(children.iter().map(|c| self.child(c, s)).collect()),
            K::NewState { value, name, schema, ty } => {
                K::NewState { value: self.boxed(value, s), name: name.clone(), schema: schema.clone(), ty: ty.clone() }
            }
            K::NewDerived { thunk, name } => K::NewDerived { thunk: self.boxed(thunk, s), name: name.clone() },
        }
    }

    fn all(&mut self, items: &[Expr], s: &Subst) -> Vec<Expr> {
        items.iter().map(|x| self.rewrite(x, s)).collect()
    }

    fn boxed(&mut self, x: &Expr, s: &Subst) -> Box<Expr> {
        Box::new(self.rewrite(x, s))
    }

    fn fields(&mut self, fields: &[(std::sync::Arc<str>, Expr)], s: &Subst) -> Vec<(std::sync::Arc<str>, Expr)> {
        fields.iter().map(|(label, x)| (label.clone(), self.rewrite(x, s))).collect()
    }

    fn stmt(&mut self, st: &Stmt, s: &Subst) -> Stmt {
        match st {
            Stmt::Let { slot, value } => Stmt::Let { slot: *slot, value: self.rewrite(value, s) },
            Stmt::Assign { slot, value } => Stmt::Assign { slot: *slot, value: self.rewrite(value, s) },
            Stmt::WriteState { slot, value, name, span } => {
                Stmt::WriteState { slot: *slot, value: self.rewrite(value, s), name: name.clone(), span: *span }
            }
            Stmt::Update { slot, root, path, value, span } => Stmt::Update {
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
            Child::Select { select, branches } => {
                Child::Select { select: self.boxed(select, s), branches: self.all(branches, s) }
            }
            Child::Each { items, key, body, key_span } => Child::Each {
                items: self.boxed(items, s),
                key: self.boxed(key, s),
                body: self.boxed(body, s),
                key_span: *key_span,
            },
        }
    }
}

/// The nesting depth of a type: 1 for a type without arguments.
fn ty_depth(ty: &Ty) -> usize {
    1 + match ty {
        Ty::Fn(params, ret) => params.iter().map(ty_depth).chain([ty_depth(ret)]).max().unwrap_or(0),
        Ty::Tuple(items) => items.iter().map(ty_depth).max().unwrap_or(0),
        Ty::Record(fields, _) => fields.iter().map(|(_, t)| ty_depth(t)).max().unwrap_or(0),
        Ty::Enum { args, .. } => args.iter().map(ty_depth).max().unwrap_or(0),
        Ty::Alias { ty, .. } => ty_depth(ty),
        Ty::Array(t) => ty_depth(t),
        Ty::Map(k, v) => ty_depth(k).max(ty_depth(v)),
        _ => 0,
    }
}

/// The variables of a function that its instances have a type for. The checker puts the variables of a body in the type of
/// its function, except those of a `let` it generalises (SPEC 6.2): `split_let` copies such a local per use, so an instance
/// does not bind them (its name stays `main`, not `main[()]`). A lambda's body can show a variable of its creating
/// instance, which the substitution of the use binds (a prop's closure, 70-D).
struct Vars {
    /// Those of its type and of its props (`props_vars`).
    props: BTreeSet<u32>,
    /// Those of its body (`body_vars`): an instance has one only when the substitution of its use binds it.
    body: BTreeSet<u32>,
}

impl Vars {
    fn of(program: &Program, function: FnId) -> Vars {
        let mut body = BTreeSet::new();
        body_vars(program, &program.functions[function].body, &mut body);
        Vars { props: props_vars(program, function), body }
    }
}

/// The variables of a component's props (SPEC 6.2): those of its function type, and those of its props' types. The
/// props record holds the signal of each prop, so the function type does not show the props' variables (70-D).
fn props_vars(program: &Program, function: FnId) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    ty_vars(&program.functions[function].ty, &mut out);
    if let Some(component) = component_at(program, function) {
        for prop in &component.props {
            ty_vars(&prop.ty, &mut out);
        }
    }
    out
}

/// The component whose function is `function`, if it is one.
fn component_at(program: &Program, function: FnId) -> Option<&Component> {
    program.components.iter().find(|c| c.function == function)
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

/// Every variable of the body `e`, and of the lambdas it creates (their bodies share the variables of the function). For an
/// ordinary function these are variables of its type (the checker's invariant, `verify_tests`); a component's prop closure
/// has one its props record does not show (70-D), so an instance takes these variables (`Vars`).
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

/// Whether `e` can be copied without changing the program: a literal, a function or built-in, a read of a local, or a
/// lambda, and a tuple, array, record or variant of such values. A `let` is split only when its value is pure.
fn pure_value(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Length(_)
        | ExprKind::Duration(_)
        | ExprKind::Color(_)
        | ExprKind::Bool(_)
        | ExprKind::Unit
        | ExprKind::Local(_)
        | ExprKind::Function(_)
        | ExprKind::Builtin(_)
        | ExprKind::Lambda { .. } => true,
        ExprKind::Str(parts) => parts.iter().all(|p| matches!(p, StrPart::Text(_))),
        ExprKind::Tuple(items) | ExprKind::Array(items) | ExprKind::Variant { args: items, .. } => {
            items.iter().all(pure_value)
        }
        ExprKind::Record(fields) => fields.iter().all(|(_, x)| pure_value(x)),
        _ => false,
    }
}

/// Collects the concrete types (under `s`) at which `e` reads `slot` of its frame, and sets `captured` when a lambda in
/// `e` captures `slot`. A lambda's body is another frame, so it is not searched.
fn collect_uses(e: &Expr, slot: usize, s: &Subst, uses: &mut Vec<Ty>, captured: &mut bool) {
    match &e.kind {
        ExprKind::Local(v) if *v == slot => {
            let ty = subst::close(&e.ty, s);
            if !uses.contains(&ty) {
                uses.push(ty);
            }
        }
        ExprKind::Lambda { captures, .. } | ExprKind::LambdaInstance { captures, .. } if captures.contains(&slot) => {
            *captured = true;
        }
        _ => {}
    }
    for child in children(e) {
        collect_uses(child, slot, s, uses, captured);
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
        ExprKind::InterpCall { args, .. } => args.iter().collect(),
        ExprKind::Native { args, .. }
        | ExprKind::Tuple(args)
        | ExprKind::Array(args)
        | ExprKind::Vector { args }
        | ExprKind::Variant { args, .. } => args.iter().collect(),
        ExprKind::Index { base, index } => vec![&**base, &**index],
        ExprKind::For { iter, body, .. } => vec![&**iter, &**body],
        ExprKind::Record(fields) => fields.iter().map(|(_, x)| x).collect(),
        ExprKind::RecordUpdate { base, fields } => {
            std::iter::once(&**base).chain(fields.iter().map(|(_, x)| x)).collect()
        }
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
        Stmt::Let { value, .. }
        | Stmt::Assign { value, .. }
        | Stmt::WriteState { value, .. }
        | Stmt::Update { value, .. } => {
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

/// The body of an instance as text for `kachel dump --stage=mono` (ADR 0044): one expression or statement per line, two
/// spaces of indentation per level, each expression as `head : type`. It is for reading, not for parsing.
pub fn body_lines(body: &Expr) -> Vec<String> {
    body_lines_with(body, &|_| None)
}

/// The lines of `body` as `body_lines` gives them, with `note(e)`, when it is `Some`, appended to the head line of `e`
/// (`kachel dump --stage=low` shows the reference counts this way).
pub fn body_lines_with(body: &Expr, note: &dyn Fn(&Expr) -> Option<String>) -> Vec<String> {
    let mut out = Vec::new();
    expr_lines(body, 0, &mut out, note);
    out
}

fn line(out: &mut Vec<String>, depth: usize, text: String) {
    out.push(format!("{}{text}", "  ".repeat(depth)));
}

fn expr_lines(e: &Expr, depth: usize, out: &mut Vec<String>, note: &dyn Fn(&Expr) -> Option<String>) {
    let suffix = note(e).map(|n| format!(" ; {n}")).unwrap_or_default();
    line(out, depth, format!("{} : {}{suffix}", head(&e.kind), e.ty));
    kind_lines(&e.kind, depth + 1, out, note);
}

/// What an expression is, without its children.
fn head(kind: &ExprKind) -> String {
    match kind {
        ExprKind::Int(n) => format!("int {n}"),
        ExprKind::Float(f) => format!("float {f:?}"),
        ExprKind::Length(px) => format!("length {px:?}"),
        ExprKind::Duration(ms) => format!("duration {ms}ms"),
        ExprKind::Color(rgba) => format!("color {rgba:?}"),
        ExprKind::Str(_) => "string".to_string(),
        ExprKind::Bool(b) => format!("bool {b}"),
        ExprKind::Unit => "unit".to_string(),
        ExprKind::Local(slot) => format!("local {slot}"),
        ExprKind::Global(global) => format!("global {global}"),
        ExprKind::Function(function) => format!("function {function}"),
        ExprKind::Instance(instance) => format!("instance {instance}"),
        ExprKind::Lambda { func, captures } => format!("lambda {func} captures {captures:?}"),
        ExprKind::LambdaInstance { instance, captures } => format!("lambda instance {instance} captures {captures:?}"),
        ExprKind::Builtin(builtin) => format!("builtin {}", builtin.name()),
        ExprKind::Native { native, .. } => format!("native {native:?}"),
        ExprKind::Call { tail, .. } => format!("call tail={tail}"),
        ExprKind::InterpCall { function, subst, .. } => {
            let types: Vec<String> = subst.values().map(|t| t.to_string()).collect();
            format!("interp call {function} [{}]", types.join(", "))
        }
        ExprKind::Tuple(_) => "tuple".to_string(),
        ExprKind::Vector { .. } => "vector".to_string(),
        ExprKind::Array(_) => "array".to_string(),
        ExprKind::Index { .. } => "index".to_string(),
        ExprKind::For { pat, .. } => format!("for {pat:?}"),
        ExprKind::Record(fields) => format!("record {}", labels(fields.iter().map(|(l, _)| l))),
        ExprKind::RecordUpdate { fields, .. } => format!("record update {}", labels(fields.iter().map(|(l, _)| l))),
        ExprKind::Field { label, .. } => format!("field {label}"),
        ExprKind::TupleItem { index, .. } => format!("tuple item {index}"),
        ExprKind::Neg(_) => "neg".to_string(),
        ExprKind::Not(_) => "not".to_string(),
        ExprKind::Binary { op, .. } => format!("binary {op:?}"),
        ExprKind::If { .. } => "if".to_string(),
        ExprKind::While { .. } => "while".to_string(),
        ExprKind::Block { .. } => "block".to_string(),
        ExprKind::Variant { enum_id, tag, .. } => format!("variant enum {enum_id} tag {tag}"),
        ExprKind::Try { ok_tag, .. } => format!("try ok_tag {ok_tag}"),
        ExprKind::Assert { text, .. } => format!("assert {text:?}"),
        ExprKind::JsonDecode { .. } => "json.decode".to_string(),
        ExprKind::Match { .. } => "match".to_string(),
        ExprKind::Element { kind, .. } => format!("element {kind:?}"),
        ExprKind::Children(_) => "children".to_string(),
        ExprKind::Signal(slot) => format!("signal {slot}"),
        ExprKind::NewState { name, .. } => format!("state {name}"),
        ExprKind::NewDerived { name, .. } => format!("derived {name}"),
    }
}

fn labels<'a>(labels: impl Iterator<Item = &'a std::sync::Arc<str>>) -> String {
    let names: Vec<&str> = labels.map(|l| &**l).collect();
    format!("{{{}}}", names.join(", "))
}

/// The children of an expression, each as lines of its own, in source order.
fn kind_lines(kind: &ExprKind, depth: usize, out: &mut Vec<String>, note: &dyn Fn(&Expr) -> Option<String>) {
    match kind {
        ExprKind::Str(parts) => {
            for part in parts {
                match part {
                    StrPart::Text(text) => line(out, depth, format!("text {text:?}")),
                    StrPart::Expr(x) => expr_lines(x, depth, out, note),
                }
            }
        }
        ExprKind::Call { callee, args, .. } => {
            expr_lines(callee, depth, out, note);
            args.iter().for_each(|a| expr_lines(a, depth, out, note));
        }
        ExprKind::InterpCall { args, .. } => args.iter().for_each(|a| expr_lines(a, depth, out, note)),
        ExprKind::Native { args, .. }
        | ExprKind::Tuple(args)
        | ExprKind::Array(args)
        | ExprKind::Vector { args }
        | ExprKind::Variant { args, .. } => {
            args.iter().for_each(|a| expr_lines(a, depth, out, note));
        }
        ExprKind::Index { base, index } => {
            expr_lines(base, depth, out, note);
            expr_lines(index, depth, out, note);
        }
        ExprKind::For { iter, body, .. } => {
            expr_lines(iter, depth, out, note);
            expr_lines(body, depth, out, note);
        }
        ExprKind::Record(fields) => fields_lines(fields, depth, out, note),
        ExprKind::RecordUpdate { base, fields } => {
            expr_lines(base, depth, out, note);
            fields_lines(fields, depth, out, note);
        }
        ExprKind::Field { base, .. } | ExprKind::TupleItem { base, .. } => expr_lines(base, depth, out, note),
        ExprKind::Neg(x) | ExprKind::Not(x) => expr_lines(x, depth, out, note),
        ExprKind::Binary { lhs, rhs, .. } => {
            expr_lines(lhs, depth, out, note);
            expr_lines(rhs, depth, out, note);
        }
        ExprKind::If { cond, then, els } => {
            expr_lines(cond, depth, out, note);
            expr_lines(then, depth, out, note);
            expr_lines(els, depth, out, note);
        }
        ExprKind::While { cond, body } => {
            expr_lines(cond, depth, out, note);
            expr_lines(body, depth, out, note);
        }
        ExprKind::Block { stmts, tail } => {
            stmts.iter().for_each(|st| stmt_lines(st, depth, out, note));
            if let Some(t) = tail {
                expr_lines(t, depth, out, note);
            }
        }
        ExprKind::Try { operand, .. } => expr_lines(operand, depth, out, note),
        ExprKind::Assert { cond, .. } => expr_lines(cond, depth, out, note),
        ExprKind::JsonDecode { arg, .. } => expr_lines(arg, depth, out, note),
        ExprKind::Match { scrutinee, arms } => {
            expr_lines(scrutinee, depth, out, note);
            for arm in arms {
                line(out, depth, format!("arm {:?}", arm.pat));
                if let Some(guard) = &arm.guard {
                    line(out, depth + 1, "guard".to_string());
                    expr_lines(guard, depth + 2, out, note);
                }
                expr_lines(&arm.body, depth + 1, out, note);
            }
        }
        ExprKind::Element { props, children, .. } => {
            fields_lines(props, depth, out, note);
            children.iter().for_each(|c| child_lines(c, depth, out, note));
        }
        ExprKind::Children(children) => children.iter().for_each(|c| child_lines(c, depth, out, note)),
        ExprKind::NewState { value, .. } => expr_lines(value, depth, out, note),
        ExprKind::NewDerived { thunk, .. } => expr_lines(thunk, depth, out, note),
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Length(_)
        | ExprKind::Duration(_)
        | ExprKind::Color(_)
        | ExprKind::Bool(_)
        | ExprKind::Unit
        | ExprKind::Local(_)
        | ExprKind::Global(_)
        | ExprKind::Function(_)
        | ExprKind::Instance(_)
        | ExprKind::Lambda { .. }
        | ExprKind::LambdaInstance { .. }
        | ExprKind::Builtin(_)
        | ExprKind::Signal(_) => {}
    }
}

fn fields_lines(
    fields: &[(std::sync::Arc<str>, Expr)],
    depth: usize,
    out: &mut Vec<String>,
    note: &dyn Fn(&Expr) -> Option<String>,
) {
    for (label, x) in fields {
        line(out, depth, format!("{label} ="));
        expr_lines(x, depth + 1, out, note);
    }
}

fn stmt_lines(st: &Stmt, depth: usize, out: &mut Vec<String>, note: &dyn Fn(&Expr) -> Option<String>) {
    match st {
        Stmt::Let { slot, value } => {
            line(out, depth, format!("let {slot} ="));
            expr_lines(value, depth + 1, out, note);
        }
        Stmt::Assign { slot, value } => {
            line(out, depth, format!("set {slot} ="));
            expr_lines(value, depth + 1, out, note);
        }
        Stmt::WriteState { slot, value, name, .. } => {
            line(out, depth, format!("write state {slot} {name} ="));
            expr_lines(value, depth + 1, out, note);
        }
        Stmt::Update { slot, root, path, value, .. } => {
            line(out, depth, format!("update {slot} {path:?} : {root} ="));
            expr_lines(value, depth + 1, out, note);
        }
        Stmt::Expr(e) => expr_lines(e, depth, out, note),
        Stmt::Return(e) => {
            line(out, depth, "return".to_string());
            expr_lines(e, depth + 1, out, note);
        }
        Stmt::Break => line(out, depth, "break".to_string()),
        Stmt::Continue => line(out, depth, "continue".to_string()),
    }
}

fn child_lines(c: &Child, depth: usize, out: &mut Vec<String>, note: &dyn Fn(&Expr) -> Option<String>) {
    match c {
        Child::One(e) => expr_lines(e, depth, out, note),
        Child::Select { select, branches } => {
            line(out, depth, "select".to_string());
            expr_lines(select, depth + 1, out, note);
            for (i, branch) in branches.iter().enumerate() {
                line(out, depth, format!("branch {i}"));
                expr_lines(branch, depth + 1, out, note);
            }
        }
        Child::Each { items, key, body, .. } => {
            line(out, depth, "each".to_string());
            expr_lines(items, depth + 1, out, note);
            expr_lines(key, depth + 1, out, note);
            expr_lines(body, depth + 1, out, note);
        }
    }
}

/// The instances an instance's body refers to: the direct callees, the functions used as values, and the lambdas it
/// makes, each once, in ascending order (the body of a lambda is its own instance, reached through `LambdaInstance`).
pub fn referenced_instances(body: &Expr) -> Vec<usize> {
    fn collect(e: &Expr, out: &mut Vec<usize>) {
        match &e.kind {
            ExprKind::Instance(instance) | ExprKind::LambdaInstance { instance, .. } => out.push(*instance),
            _ => {}
        }
        for child in children(e) {
            collect(child, out);
        }
    }
    let mut out = Vec::new();
    collect(body, &mut out);
    out.sort_unstable();
    out.dedup();
    out
}
