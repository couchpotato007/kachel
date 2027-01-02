//! The reference-counting plan of a function body (ADR 0054, points 2 and 7). For each read of a local the plan says
//! whether it duplicates the value (`Dup`: the slot keeps its reference, the read retains) or moves it (`Move`: the
//! read is the slot's last use, so it hands over the slot's reference and the slot is cleared). The lowering follows
//! the plan; a read the plan does not mention is a `Dup`.
//!
//! Reads are identified by the address of their `Expr` in the body the plan was computed from: the body is borrowed for
//! the whole compilation, so the addresses are stable, and the lowering looks up the very node it compiles.
//!
//! The analysis is a backward liveness pass over the structured body, in evaluation order (left to right, as the
//! lowering evaluates it). A loop is iterated to a fixpoint, `break` and `continue` go to the loop's exit and header,
//! and `if`, `match` and `&&`/`||` join their paths. Whatever the pass does not model (`Element`, `Children`) keeps
//! every slot live, so the reads before it are `Dup`. Only the slots the frame owns can move: the parameters and the
//! slots of `let`s, not the captured ones (their copies are the closure's business) and not the bindings of patterns.

use kachel_ir::{runs_on_words, Arm, BinOp, Expr, ExprKind, MatchPat, PathStep, Stmt, StrPart, Ty};
use std::collections::HashMap;

/// How a read of a local is compiled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Read {
    /// The read retains the value: the slot keeps its reference.
    Dup,
    /// The read is the slot's last use: it takes over the slot's reference, and the slot is cleared.
    Move,
    /// The read is a borrow (ADR 0054, 67-C point 1): the consumer only looks at the value, so the read neither retains
    /// nor clears the slot, and the consumer does not release the words. The slot keeps them for the whole consumer.
    Borrow,
}

/// What the parameter inference needs of an instance (ADR 0054, point 3): its body, its frame, which of its parameters
/// hold a counted word, and whether it is a closure entry (its parameters are owned: its callers are closures).
pub(crate) struct FuncInfo<'a> {
    pub body: &'a Expr,
    pub slots: usize,
    pub params: usize,
    pub captures: &'a [usize],
    /// Per parameter: whether its value has a counted word. An uncounted parameter is never borrowed.
    pub counted: Vec<bool>,
    pub closure: bool,
}

/// Whether an arm of a `match` on a value of the given type builds its value into the scrutinee's object: the lowering's
/// answer for the arm (its pattern) and the constructor (ADR 0054, 67-D point 3). The plan asks it only for an arm whose
/// scrutinee is dead after the match, and whose value is a constructor.
pub(crate) type ReuseShape<'a> = &'a dyn Fn(&Arm, &Ty, &Expr) -> bool;

/// The borrow signature of each instance: per parameter, whether the instance borrows it (ADR 0054, 67-C point 2). The
/// signatures are inferred per strongly connected component, callees first. Each component starts from "all counted
/// parameters borrowed", and a parameter becomes owned when a read of it is not a borrow (it is returned, stored, passed
/// to an owned parameter, or the body assigns it), or when a tail call of a member passes an owned value to it (the
/// frame releases that value before the call, so the callee must own it: ADR 0054, point 4). A parameter that is the
/// scrutinee of a reuse arm is owned too (67-D point 3: the arm takes its object). The owned flags only grow, so the
/// iteration ends. A closure entry's parameters are owned.
pub(crate) fn borrow_signatures(funcs: &[FuncInfo], shape: ReuseShape) -> Vec<Vec<bool>> {
    let edges: Vec<Vec<usize>> = funcs.iter().map(|f| kachel_ir::referenced_instances(f.body)).collect();
    let mut owned: Vec<Vec<bool>> = funcs.iter().map(|f| vec![f.closure; f.counted.len()]).collect();
    let mut sigs: Vec<Vec<bool>> = vec![Vec::new(); funcs.len()];
    let refresh = |sigs: &mut Vec<Vec<bool>>, owned: &[Vec<bool>], m: usize| {
        sigs[m] = funcs[m].counted.iter().zip(&owned[m]).map(|(counted, owned)| *counted && !owned).collect();
    };
    for m in 0..funcs.len() {
        refresh(&mut sigs, &owned, m);
    }
    for component in crate::keys::strongly_connected_components(&edges) {
        loop {
            let mut changed = false;
            for &m in &component {
                let f = &funcs[m];
                let plan = RcPlan::for_body_with(f.body, f.slots, f.params, f.captures, &sigs[m], &sigs, shape);
                for (p, counted) in f.counted.iter().enumerate() {
                    if !*counted || owned[m][p] {
                        continue;
                    }
                    let not_borrowed_read =
                        plan.slot_reads.iter().any(|(slot, read)| *slot == p && *read != Read::Borrow);
                    if not_borrowed_read || writes(f.body, p) {
                        owned[m][p] = true;
                        changed = true;
                    }
                }
                for site in &plan.tails {
                    if !component.contains(&site.callee) {
                        continue;
                    }
                    let callee = &funcs[site.callee];
                    for (i, frame_owned) in site.frame_owned.iter().enumerate() {
                        if *frame_owned && callee.counted.get(i) == Some(&true) && !owned[site.callee][i] {
                            owned[site.callee][i] = true;
                            changed = true;
                        }
                    }
                }
            }
            for &m in &component {
                refresh(&mut sigs, &owned, m);
            }
            if !changed {
                break;
            }
        }
    }
    sigs
}

/// The reads of one body, by the address of the `Expr` that reads.
#[derive(Debug, Default)]
pub(crate) struct RcPlan {
    reads: HashMap<usize, Read>,
    /// The slots the frame owns, in slot order: the counted words of these are released when the function leaves.
    owned: Vec<usize>,
    /// The kind of each read of a local, with the slot it reads (for the parameter inference).
    pub(crate) slot_reads: Vec<(usize, Read)>,
    /// The tail calls of direct instances in the body (for the parameter inference).
    pub(crate) tails: Vec<TailSite>,
    /// The reuse arms: by the address of the arm, the address of the constructor the arm builds in the scrutinee's object.
    reuse: HashMap<usize, usize>,
}

/// A tail call of a direct instance: its callee, and for each argument whether the frame owns the argument's value (an
/// argument that is not a borrowed parameter of the caller). The frame releases what it owns before a tail call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TailSite {
    pub callee: usize,
    pub frame_owned: Vec<bool>,
}

/// The slots of a frame (indexed by slot) that a set of live slots holds.
type Live = Vec<bool>;

impl RcPlan {
    /// The plan of `body`, the body of a function with `slots` local slots, of which the first `params` are its
    /// parameters, and whose captured slots are `captures` (a lambda's; empty for a function item). Every parameter is
    /// owned, and no callee borrows (the plan of an instance with no borrowed parameters).
    #[cfg(test)]
    pub(crate) fn for_body(body: &Expr, slots: usize, params: usize, captures: &[usize]) -> RcPlan {
        RcPlan::for_body_with(body, slots, params, captures, &[], &[], &|_, _, _| false)
    }

    /// The plan of `body` (see `for_body`), where the parameters `borrowed` (per parameter) are not owned by the frame,
    /// and the direct calls of instances follow the borrow signatures `sigs` (per instance, per parameter). `shape` says
    /// which arms are reuse arms.
    pub(crate) fn for_body_with(
        body: &Expr,
        slots: usize,
        params: usize,
        captures: &[usize],
        borrowed: &[bool],
        sigs: &[Vec<bool>],
        shape: ReuseShape,
    ) -> RcPlan {
        let borrowed_slot: Vec<bool> =
            (0..slots).map(|slot| slot < params && borrowed.get(slot) == Some(&true)).collect();
        let mut owned: Vec<bool> = (0..slots).map(|slot| slot < params && !borrowed_slot[slot]).collect();
        mark_lets(body, &mut owned);
        for &slot in captures {
            if let Some(flag) = owned.get_mut(slot) {
                *flag = false;
            }
        }
        let owned_slots = owned.iter().enumerate().filter(|(_, flag)| **flag).map(|(slot, _)| slot).collect();
        let mut analysis = Analysis {
            owned,
            slots,
            reads: HashMap::new(),
            read_slots: HashMap::new(),
            loops: Vec::new(),
            sigs,
            borrowed: borrowed_slot,
            tails: Vec::new(),
            shape,
            reuse: HashMap::new(),
        };
        analysis.live(body, vec![false; slots]);
        let slot_reads = analysis
            .reads
            .iter()
            .filter_map(|(addr, read)| analysis.read_slots.get(addr).map(|slot| (*slot, *read)))
            .collect();
        RcPlan { reads: analysis.reads, owned: owned_slots, slot_reads, tails: analysis.tails, reuse: analysis.reuse }
    }

    /// The constructor that the reuse arm `arm` builds in the scrutinee's object, when the arm is a reuse arm (ADR 0054,
    /// 67-D point 3). Its address is `addr_of` of the constructor.
    pub(crate) fn reuse_of(&self, arm: &Arm) -> Option<usize> {
        self.reuse.get(&(arm as *const Arm as usize)).copied()
    }

    /// Whether some arm of `arms` is a reuse arm.
    pub(crate) fn has_reuse_arm(&self, arms: &[Arm]) -> bool {
        arms.iter().any(|arm| self.reuse_of(arm).is_some())
    }

    /// Whether `e` is the constructor of a reuse arm (it is built in the scrutinee's object).
    pub(crate) fn is_reuse_ctor(&self, e: &Expr) -> bool {
        self.reuse.values().any(|ctor| *ctor == addr(e))
    }

    /// The slots the frame owns, in slot order (the ones released when the function leaves).
    pub(crate) fn owned_slots(&self) -> &[usize] {
        &self.owned
    }

    /// How the read `e` of a local is compiled. A read the plan does not know is a `Dup`.
    pub(crate) fn read(&self, e: &Expr) -> Read {
        self.reads.get(&addr(e)).copied().unwrap_or(Read::Dup)
    }
}

/// Whether `value`, the right side of an assignment to `slot`, is `append(slot, item)`: the array is used in place
/// (ADR 0047), so the slot is read by the statement itself.
pub(crate) fn is_self_append(slot: usize, value: &Expr) -> bool {
    let ExprKind::Call { callee, args, .. } = &value.kind else {
        return false;
    };
    matches!(callee.kind, ExprKind::Builtin(kachel_ir::Builtin::Append))
        && matches!(args.first().map(|a| &a.kind), Some(ExprKind::Local(s)) if *s == slot)
}

fn addr(e: &Expr) -> usize {
    e as *const Expr as usize
}

/// Marks the slots that `let`s of the body define (a `let` owns its value). A `let` the walk does not reach is not
/// marked, which only makes its reads `Dup`.
fn mark_lets(e: &Expr, owned: &mut Vec<bool>) {
    match &e.kind {
        ExprKind::Block { stmts, tail } => {
            for stmt in stmts {
                match stmt {
                    Stmt::Let { slot, value } => {
                        if let Some(flag) = owned.get_mut(*slot) {
                            *flag = true;
                        }
                        mark_lets(value, owned);
                    }
                    Stmt::Assign { value, .. }
                    | Stmt::WriteState { value, .. }
                    | Stmt::Update { value, .. }
                    | Stmt::Return(value) => mark_lets(value, owned),
                    Stmt::Expr(value) => mark_lets(value, owned),
                    Stmt::Break | Stmt::Continue => {}
                }
            }
            if let Some(tail) = tail {
                mark_lets(tail, owned);
            }
        }
        _ => {
            if let Some(children) = subexprs(e) {
                for child in children {
                    mark_lets(child, owned);
                }
            }
        }
    }
}

/// The expressions of `e` that are evaluated in its own frame, in evaluation order, for the kinds whose children are
/// plain expressions. `None` for a kind that holds statements the walk does not model (`Element`, `Children`).
/// `Block` is not covered here: its statements are walked by the caller.
fn subexprs(e: &Expr) -> Option<Vec<&Expr>> {
    let items: Vec<&Expr> = match &e.kind {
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
        | ExprKind::Signal(_) => vec![],
        ExprKind::Str(parts) => parts
            .iter()
            .filter_map(|p| match p {
                StrPart::Expr(x) => Some(x),
                StrPart::Text(_) => None,
            })
            .collect(),
        ExprKind::Native { args, .. } | ExprKind::InterpCall { args, .. } | ExprKind::Vector { args } => {
            args.iter().collect()
        }
        ExprKind::Tuple(items) | ExprKind::Array(items) => items.iter().collect(),
        ExprKind::Variant { args, .. } => args.iter().collect(),
        ExprKind::Call { callee, args, .. } => std::iter::once(&**callee).chain(args.iter()).collect(),
        ExprKind::Index { base, index } => vec![&**base, &**index],
        ExprKind::Record(fields) => fields.iter().map(|(_, x)| x).collect(),
        ExprKind::RecordUpdate { base, fields } => {
            std::iter::once(&**base).chain(fields.iter().map(|(_, x)| x)).collect()
        }
        ExprKind::Field { base, .. } | ExprKind::TupleItem { base, .. } => vec![&**base],
        ExprKind::Neg(x) | ExprKind::Not(x) => vec![&**x],
        ExprKind::Binary { lhs, rhs, .. } => vec![&**lhs, &**rhs],
        ExprKind::If { cond, then, els } => vec![&**cond, &**then, &**els],
        ExprKind::While { cond, body } => vec![&**cond, &**body],
        ExprKind::For { iter, body, .. } => vec![&**iter, &**body],
        ExprKind::Block { .. } => vec![],
        ExprKind::Try { operand, .. } => vec![&**operand],
        ExprKind::Assert { cond, .. } => vec![&**cond],
        ExprKind::JsonDecode { arg, .. } => vec![&**arg],
        ExprKind::Match { scrutinee, arms } => {
            let mut out = vec![&**scrutinee];
            for arm in arms {
                if let Some(guard) = &arm.guard {
                    out.push(guard);
                }
                out.push(&arm.body);
            }
            out
        }
        ExprKind::NewState { value, .. } => vec![&**value],
        ExprKind::NewDerived { thunk, .. } => vec![&**thunk],
        ExprKind::Element { .. } | ExprKind::Children(_) => return None,
    };
    Some(items)
}

/// Whether the fields of `{base with fields}` are evaluated before the base: when the base is a local that no field
/// assigns, the base is read last, so its last use is that read and the fields' reads of it duplicate (ADR 0054,
/// point 4). The lowering and the analysis both use this.
pub(crate) fn fields_first(base: &Expr, fields: &[(std::sync::Arc<str>, Expr)]) -> bool {
    matches!(base.kind, ExprKind::Local(s) if !fields.iter().any(|(_, x)| writes(x, s)))
}

/// Whether the statements of `e` assign slot `slot` (a `let`, an assignment, an update or a state write), anywhere in
/// `e`. Conservative: a kind the walk does not model counts as writing.
fn writes(e: &Expr, slot: usize) -> bool {
    match &e.kind {
        ExprKind::Block { stmts, tail } => {
            stmts.iter().any(|stmt| match stmt {
                Stmt::Let { slot: s, value }
                | Stmt::Assign { slot: s, value }
                | Stmt::WriteState { slot: s, value, .. } => *s == slot || writes(value, slot),
                Stmt::Update { slot: s, value, .. } => *s == slot || writes(value, slot),
                Stmt::Expr(value) | Stmt::Return(value) => writes(value, slot),
                Stmt::Break | Stmt::Continue => false,
            }) || tail.as_deref().is_some_and(|t| writes(t, slot))
        }
        _ => match subexprs(e) {
            Some(children) => children.into_iter().any(|child| writes(child, slot)),
            None => true,
        },
    }
}

/// Whether an arm assigns slot `slot`, in its guard or its body.
fn arm_writes(arm: &Arm, slot: usize) -> bool {
    writes(&arm.body, slot) || arm.guard.as_ref().is_some_and(|guard| writes(guard, slot))
}

/// The slots that a pattern binds, in order.
fn pattern_slots(pat: &MatchPat, out: &mut Vec<usize>) {
    match pat {
        MatchPat::Bind(slot) => out.push(*slot),
        MatchPat::Variant { args, .. } => args.iter().for_each(|p| pattern_slots(p, out)),
        MatchPat::Tuple(pats) => pats.iter().for_each(|p| pattern_slots(p, out)),
        MatchPat::Record(fields) => fields.iter().for_each(|(_, p)| pattern_slots(p, out)),
        MatchPat::Wild | MatchPat::Lit(_) => {}
    }
}

/// The address of `e`, the key of a read or of a constructor in the plan (`RcPlan::read`, `RcPlan::reuse_of`).
pub(crate) fn addr_of(e: &Expr) -> usize {
    addr(e)
}

/// The value of an arm: its body, or the last expression of its block (through nested blocks).
fn arm_value(e: &Expr) -> &Expr {
    match &e.kind {
        ExprKind::Block { tail: Some(tail), .. } => arm_value(tail),
        _ => e,
    }
}

/// Whether `e` is a constructor whose object a reuse arm can build in place: a variant, a record or a tuple literal (the
/// shape decides whether the value has an object at all).
fn is_constructor(e: &Expr) -> bool {
    matches!(e.kind, ExprKind::Variant { .. } | ExprKind::Record(_) | ExprKind::Tuple(_))
}

/// Whether an arm reads or assigns slot `slot`, in its guard or its body (a pattern binds fresh slots, so it does not).
fn mentions_arm(arm: &Arm, slot: usize) -> bool {
    mentions(&arm.body, slot) || arm.guard.as_ref().is_some_and(|guard| mentions(guard, slot))
}

/// Whether `e` reads or assigns slot `slot` anywhere (conservative: a kind the walk does not model counts as a mention).
fn mentions(e: &Expr, slot: usize) -> bool {
    match &e.kind {
        ExprKind::Local(s) | ExprKind::Signal(s) => *s == slot,
        ExprKind::Lambda { captures, .. } | ExprKind::LambdaInstance { captures, .. } => captures.contains(&slot),
        ExprKind::Block { stmts, tail } => {
            stmts.iter().any(|stmt| match stmt {
                Stmt::Let { slot: s, value }
                | Stmt::Assign { slot: s, value }
                | Stmt::WriteState { slot: s, value, .. } => *s == slot || mentions(value, slot),
                Stmt::Update { slot: s, path, value, .. } => {
                    *s == slot
                        || mentions(value, slot)
                        || path.iter().any(|step| matches!(step, PathStep::Index(i) if *i == slot))
                }
                Stmt::Expr(value) | Stmt::Return(value) => mentions(value, slot),
                Stmt::Break | Stmt::Continue => false,
            }) || tail.as_deref().is_some_and(|t| mentions(t, slot))
        }
        _ => match subexprs(e) {
            Some(children) => children.into_iter().any(|child| mentions(child, slot)),
            None => true,
        },
    }
}

/// The live slots of a loop being analysed: where `break` and `continue` go.
struct LoopCtx {
    exit: Live,
    header: Live,
}

struct Analysis<'a> {
    /// The slots the frame owns (`mark_lets`, the parameters that are not borrowed; not the captures).
    owned: Vec<bool>,
    slots: usize,
    reads: HashMap<usize, Read>,
    /// The slot each read in `reads` reads, by the same address.
    read_slots: HashMap<usize, usize>,
    loops: Vec<LoopCtx>,
    /// The borrow signature of each instance, by instance index: the direct calls borrow what these say.
    sigs: &'a [Vec<bool>],
    /// Per slot: whether it is a borrowed parameter of the body (the frame does not own its value).
    borrowed: Vec<bool>,
    /// The tail calls of direct instances met so far.
    tails: Vec<TailSite>,
    /// The reuse arms met so far (`RcPlan::reuse`).
    shape: ReuseShape<'a>,
    reuse: HashMap<usize, usize>,
}

fn union(a: &mut Live, b: &Live) {
    for (x, y) in a.iter_mut().zip(b) {
        *x |= *y;
    }
}

impl Analysis<'_> {
    /// Records how the read `e` of `slot` is compiled.
    fn record(&mut self, e: &Expr, slot: usize, read: Read) {
        self.reads.insert(addr(e), read);
        self.read_slots.insert(addr(e), slot);
    }

    /// Whether argument `index` of a call of instance `callee` is borrowed by the callee.
    fn borrows_arg(&self, callee: usize, index: usize) -> bool {
        self.sigs.get(callee).and_then(|sig| sig.get(index)).copied().unwrap_or(false)
    }

    fn all(&self) -> Live {
        vec![true; self.slots]
    }

    /// Marks slot `slot` as owned by the frame (a binding of a reuse arm, see `live`).
    fn set_owned(owned: &mut [bool], slot: usize) {
        if let Some(flag) = owned.get_mut(slot) {
            *flag = true;
        }
    }

    fn set(live: &mut Live, slot: usize) {
        if let Some(flag) = live.get_mut(slot) {
            *flag = true;
        }
    }

    fn clear(live: &mut Live, slot: usize) {
        if let Some(flag) = live.get_mut(slot) {
            *flag = false;
        }
    }

    fn holds(live: &Live, slot: usize) -> bool {
        live.get(slot).copied().unwrap_or(true)
    }

    /// The live slots before `items` are evaluated in order, given the live slots `after` them.
    fn seq(&mut self, items: &[&Expr], after: Live) -> Live {
        let mut live = after;
        for item in items.iter().rev() {
            live = self.live(item, live);
        }
        live
    }

    /// The live slots before the block's statements and tail, given the live slots `after` it.
    fn block(&mut self, stmts: &[Stmt], tail: Option<&Expr>, after: Live) -> Live {
        let mut live = match tail {
            Some(tail) => self.live(tail, after),
            None => after,
        };
        for stmt in stmts.iter().rev() {
            live = self.stmt(stmt, live);
        }
        live
    }

    fn stmt(&mut self, stmt: &Stmt, after: Live) -> Live {
        match stmt {
            Stmt::Let { slot, value } => {
                let mut a = after;
                Self::clear(&mut a, *slot);
                self.live(value, a)
            }
            Stmt::Assign { slot, value } => {
                if is_self_append(*slot, value) {
                    let mut a = after;
                    Self::set(&mut a, *slot);
                    let mut before = self.live(value, a);
                    Self::set(&mut before, *slot);
                    before
                } else {
                    let mut a = after;
                    Self::clear(&mut a, *slot);
                    self.live(value, a)
                }
            }
            Stmt::WriteState { slot, value, .. } => {
                let mut a = after;
                Self::set(&mut a, *slot);
                let mut before = self.live(value, a);
                Self::set(&mut before, *slot);
                before
            }
            Stmt::Update { slot, path, value, .. } => {
                let index_slots: Vec<usize> = path
                    .iter()
                    .filter_map(|step| match step {
                        PathStep::Index(s) => Some(*s),
                        PathStep::Field(_) => None,
                    })
                    .collect();
                let mut a = after;
                Self::set(&mut a, *slot);
                for s in &index_slots {
                    Self::set(&mut a, *s);
                }
                let mut before = self.live(value, a);
                Self::set(&mut before, *slot);
                for s in &index_slots {
                    Self::set(&mut before, *s);
                }
                before
            }
            Stmt::Expr(x) => self.live(x, after),
            Stmt::Return(x) => {
                let none = vec![false; self.slots];
                self.live(x, none)
            }
            Stmt::Break => match self.loops.last() {
                Some(l) => l.exit.clone(),
                None => self.all(),
            },
            Stmt::Continue => match self.loops.last() {
                Some(l) => l.header.clone(),
                None => self.all(),
            },
        }
    }

    /// The live slots before `e`, given the live slots `after` it. Records the plan of the local reads in `e`.
    fn live(&mut self, e: &Expr, after: Live) -> Live {
        match &e.kind {
            ExprKind::Local(slot) => {
                let slot = *slot;
                let owned = self.owned.get(slot).copied().unwrap_or(false);
                let read = if owned && !Self::holds(&after, slot) { Read::Move } else { Read::Dup };
                self.record(e, slot, read);
                let mut before = after;
                Self::set(&mut before, slot);
                before
            }
            ExprKind::Block { stmts, tail } => self.block(stmts, tail.as_deref(), after),
            ExprKind::Lambda { captures, .. } | ExprKind::LambdaInstance { captures, .. } => {
                let mut before = after;
                for slot in captures {
                    Self::set(&mut before, *slot);
                }
                before
            }
            ExprKind::Signal(slot) => {
                let mut before = after;
                Self::set(&mut before, *slot);
                before
            }
            ExprKind::If { cond, then, els } => {
                let mut join = self.live(then, after.clone());
                let els_live = self.live(els, after);
                union(&mut join, &els_live);
                self.live(cond, join)
            }
            ExprKind::Binary { op: BinOp::And | BinOp::Or, lhs, rhs } => {
                // The right operand may not run, so the slots it reads are live before the left one as well.
                let mut join = self.live(rhs, after.clone());
                union(&mut join, &after);
                self.live(lhs, join)
            }
            ExprKind::Field { base, .. } | ExprKind::TupleItem { base, .. } => self.consumer(&[(base, true)], after),
            ExprKind::Index { base, index } => self.consumer(&[(base, true), (index, false)], after),
            ExprKind::Binary {
                op: BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge,
                lhs,
                rhs,
            } => self.consumer(&[(lhs, true), (rhs, true)], after),
            ExprKind::Native { args, .. } => {
                let items: Vec<(&Expr, bool)> = args.iter().map(|a| (a, true)).collect();
                self.consumer(&items, after)
            }
            ExprKind::Call { callee, args, tail } => match callee.kind {
                // A direct call borrows the arguments its callee borrows; a tail call records what the frame owns.
                ExprKind::Instance(fid) => {
                    if *tail {
                        let frame_owned = args
                            .iter()
                            .map(|a| match a.kind {
                                ExprKind::Local(slot) => !self.borrowed.get(slot).copied().unwrap_or(false),
                                _ => true,
                            })
                            .collect();
                        self.tails.push(TailSite { callee: fid, frame_owned });
                    }
                    let items: Vec<(&Expr, bool)> =
                        args.iter().enumerate().map(|(i, a)| (a, self.borrows_arg(fid, i))).collect();
                    self.consumer(&items, after)
                }
                // A built-in that runs on words is a native: it borrows its arguments.
                ExprKind::Builtin(b) if runs_on_words(b) => {
                    let items: Vec<(&Expr, bool)> = args.iter().map(|a| (a, true)).collect();
                    self.consumer(&items, after)
                }
                _ => {
                    let items: Vec<&Expr> = std::iter::once(&**callee).chain(args.iter()).collect();
                    self.seq(&items, after)
                }
            },
            ExprKind::RecordUpdate { base, fields } => {
                // The base is read after the new fields when it is a local that the fields do not assign (so the base is
                // its last use, and the fields' own reads are `Dup`). Otherwise the base is read first.
                if fields_first(base, fields) {
                    let mid = self.live(base, after);
                    let items: Vec<&Expr> = fields.iter().map(|(_, x)| x).collect();
                    self.seq(&items, mid)
                } else {
                    let items: Vec<&Expr> = fields.iter().map(|(_, x)| x).collect();
                    let mid = self.seq(&items, after);
                    self.live(base, mid)
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                // An arm builds its constructor in the scrutinee's object (ADR 0054, 67-D point 3) when the scrutinee is a local
                // that is dead after the match and that no arm reads or assigns, and the arm's value is a constructor the shape
                // accepts. The scrutinee is then an owned value that the arms take over (a move, or a duplicate when the slot is
                // a borrowed parameter; `drop_reuse` tells the two apart at run time). The arms that are not reuse arms release
                // it as usual.
                if let ExprKind::Local(slot) = scrutinee.kind {
                    if !arms.iter().any(|arm| arm_writes(arm, slot)) && !Self::holds(&after, slot) {
                        let ctors: Vec<Option<usize>> = arms
                            .iter()
                            .map(|arm| {
                                let value = arm_value(&arm.body);
                                let reusable = !mentions_arm(arm, slot)
                                    && is_constructor(value)
                                    && (self.shape)(arm, &scrutinee.ty, value);
                                reusable.then(|| addr_of(value))
                            })
                            .collect();
                        for (arm, ctor) in arms.iter().zip(&ctors) {
                            let key = arm as *const Arm as usize;
                            match ctor {
                                Some(ctor) => self.reuse.insert(key, *ctor),
                                None => self.reuse.remove(&key),
                            };
                        }
                        if ctors.iter().any(Option::is_some) {
                            // The bindings of a reuse arm hold references the frame owns (`store_slot`), so the arm may move
                            // them into its constructor or a call: the reference then leaves the list without a copy, which
                            // is what keeps the cells of a recursive map unique (ADR 0054, 67-D point 3).
                            for (arm, ctor) in arms.iter().zip(&ctors) {
                                if ctor.is_some() {
                                    let mut bound = Vec::new();
                                    pattern_slots(&arm.pat, &mut bound);
                                    for slot in bound {
                                        Self::set_owned(&mut self.owned, slot);
                                    }
                                }
                            }
                            let mut next = vec![false; self.slots];
                            for arm in arms.iter().rev() {
                                next = self.arm(arm, after.clone(), next);
                            }
                            return self.live(scrutinee, next);
                        }
                    }
                }
                for arm in arms {
                    self.reuse.remove(&(arm as *const Arm as usize));
                }
                // A local scrutinee is borrowed when no arm assigns its slot: the arms (and their guards) run while the
                // scrutinee's words are looked at, so the slot is live through them and no arm moves it. Otherwise the
                // scrutinee is an owned value, as before.
                let borrowed = match scrutinee.kind {
                    ExprKind::Local(slot) if !arms.iter().any(|arm| arm_writes(arm, slot)) => Some(slot),
                    _ => None,
                };
                let mut arms_after = after;
                if let Some(slot) = borrowed {
                    Self::set(&mut arms_after, slot);
                }
                let mut next = vec![false; self.slots];
                for arm in arms.iter().rev() {
                    next = self.arm(arm, arms_after.clone(), next);
                }
                match borrowed {
                    Some(slot) => {
                        self.record(scrutinee, slot, Read::Borrow);
                        Self::set(&mut next, slot);
                        next
                    }
                    None => self.live(scrutinee, next),
                }
            }
            ExprKind::While { cond, body } => {
                let exit = after;
                let mut header = vec![false; self.slots];
                loop {
                    self.loops.push(LoopCtx { exit: exit.clone(), header: header.clone() });
                    let body_live = self.live(body, header.clone());
                    self.loops.pop();
                    let mut cond_after = body_live;
                    union(&mut cond_after, &exit);
                    let next = self.live(cond, cond_after);
                    if next == header {
                        return next;
                    }
                    header = next;
                }
            }
            ExprKind::For { iter, body, .. } => {
                let exit = after;
                let mut header = exit.clone();
                loop {
                    self.loops.push(LoopCtx { exit: exit.clone(), header: header.clone() });
                    let body_live = self.live(body, header.clone());
                    self.loops.pop();
                    let mut next = body_live;
                    union(&mut next, &exit);
                    if next == header {
                        break;
                    }
                    header = next;
                }
                self.live(iter, header)
            }
            ExprKind::Element { .. } | ExprKind::Children(_) => self.all(),
            _ => {
                // The kinds of plain expressions: their children in evaluation order (`subexprs` is `Some` for them).
                let Some(children) = subexprs(e) else {
                    return self.all();
                };
                self.seq(&children, after)
            }
        }
    }

    /// The live slots before a consumer whose operands `items` are evaluated in order, given the live slots `after` it.
    /// Each item is `(expression, borrows)`: a local operand that the consumer only looks at (`borrows`) is a `Borrow`,
    /// unless a sibling operand assigns its slot (then it duplicates). The slot of a borrowed operand stays live through
    /// the whole consumer, so no sibling moves it away. Other operands are walked as usual.
    fn consumer(&mut self, items: &[(&Expr, bool)], after: Live) -> Live {
        // The slot of each borrowing local operand, and whether the read borrows (no sibling assigns the slot).
        let mut borrowed = vec![false; items.len()];
        let mut consumer_after = after;
        for (i, &(item, borrows)) in items.iter().enumerate() {
            if let (ExprKind::Local(slot), true) = (&item.kind, borrows) {
                let written = items.iter().enumerate().any(|(j, &(other, _))| j != i && writes(other, *slot));
                if !written {
                    borrowed[i] = true;
                    Self::set(&mut consumer_after, *slot);
                }
            }
        }
        let mut live = consumer_after;
        for (i, &(item, borrows)) in items.iter().enumerate().rev() {
            match item.kind {
                ExprKind::Local(slot) if borrows => {
                    let kind = if borrowed[i] { Read::Borrow } else { Read::Dup };
                    self.record(item, slot, kind);
                    Self::set(&mut live, slot);
                }
                _ => live = self.live(item, live),
            }
        }
        live
    }

    /// The live slots before an arm of a `match`, given the live slots `after` the whole `match` and `next`, the live
    /// slots of the arms after it (where a failed pattern or guard goes).
    fn arm(&mut self, arm: &Arm, after: Live, next: Live) -> Live {
        let mut body_in = self.live(&arm.body, after);
        union(&mut body_in, &next);
        match &arm.guard {
            Some(guard) => {
                let mut passed = self.live(guard, body_in);
                union(&mut passed, &next);
                passed
            }
            None => body_in,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kachel_diag::span_of;
    use kachel_ir::{MatchPat, Ty};

    fn e(ty: Ty, kind: ExprKind) -> Expr {
        Expr { ty: ty.into(), span: span_of("", 0..0), kind }
    }

    fn local(slot: usize) -> Expr {
        e(Ty::Str, ExprKind::Local(slot))
    }

    fn text() -> Expr {
        e(Ty::Str, ExprKind::Str(vec![StrPart::Text("x".into())]))
    }

    fn block(stmts: Vec<Stmt>, tail: Option<Expr>) -> Expr {
        e(Ty::Str, ExprKind::Block { stmts, tail: tail.map(Box::new) })
    }

    fn tuple(items: Vec<Expr>) -> Expr {
        e(Ty::Tuple(vec![Ty::Str; items.len()]), ExprKind::Tuple(items))
    }

    fn comparison(lhs: Expr, rhs: Expr) -> Expr {
        e(Ty::Bool, ExprKind::Binary { op: BinOp::Eq, lhs: Box::new(lhs), rhs: Box::new(rhs) })
    }

    fn expr_stmt(x: Expr) -> Stmt {
        Stmt::Expr(x)
    }

    /// The reads of `plan` for the `Local` expressions `items`, in order.
    fn reads(plan: &RcPlan, items: &[Expr]) -> Vec<Read> {
        items.iter().map(|x| plan.read(x)).collect()
    }

    /// A tuple of two reads of a parameter: the first is `Dup`, the last is `Move`.
    #[test]
    fn a_read_followed_by_a_read_dups_and_the_last_read_moves() {
        let body = tuple(vec![local(0), local(0)]);
        let plan = RcPlan::for_body(&body, 1, 1, &[]);
        let ExprKind::Tuple(items) = &body.kind else { unreachable!() };
        assert_eq!(reads(&plan, items), vec![Read::Dup, Read::Move]);
    }

    /// A parameter read once, as the body's value: its only read is its last use.
    #[test]
    fn a_single_read_of_a_parameter_moves() {
        let body = local(0);
        let plan = RcPlan::for_body(&body, 1, 1, &[]);
        assert_eq!(plan.read(&body), Read::Move);
    }

    /// A captured slot of a lambda is not owned by the frame: its reads always duplicate.
    #[test]
    fn a_read_of_a_captured_slot_dups() {
        let body = local(0);
        let plan = RcPlan::for_body(&body, 1, 0, &[0]);
        assert_eq!(plan.read(&body), Read::Dup);
    }

    /// The slot of a `let` is owned: its read as the tail moves it.
    #[test]
    fn a_read_of_a_let_slot_as_the_tail_moves() {
        let body = block(vec![Stmt::Let { slot: 0, value: text() }], Some(local(0)));
        let plan = RcPlan::for_body(&body, 1, 0, &[]);
        let ExprKind::Block { tail: Some(tail), .. } = &body.kind else { unreachable!() };
        assert_eq!(plan.read(tail), Read::Move);
    }

    /// Each branch of an `if` is a last use on its own path.
    #[test]
    fn each_branch_of_an_if_moves_its_read() {
        let body = e(
            Ty::Str,
            ExprKind::If {
                cond: Box::new(e(Ty::Bool, ExprKind::Bool(true))),
                then: Box::new(local(0)),
                els: Box::new(local(0)),
            },
        );
        let plan = RcPlan::for_body(&body, 1, 1, &[]);
        let ExprKind::If { then, els, .. } = &body.kind else { unreachable!() };
        assert_eq!(plan.read(then), Read::Move);
        assert_eq!(plan.read(els), Read::Move);
    }

    /// A read before an assignment to the slot is a last use: the assignment redefines the slot.
    #[test]
    fn a_read_before_an_assignment_to_its_slot_moves() {
        let body = block(vec![expr_stmt(tuple(vec![local(0)])), Stmt::Assign { slot: 0, value: text() }], None);
        let plan = RcPlan::for_body(&body, 1, 1, &[]);
        let ExprKind::Block { stmts, .. } = &body.kind else { unreachable!() };
        let Stmt::Expr(read) = &stmts[0] else { unreachable!() };
        let ExprKind::Tuple(items) = &read.kind else { unreachable!() };
        assert_eq!(reads(&plan, items), vec![Read::Move]);
    }

    /// A read in a loop that the loop reads again on its next iteration duplicates.
    #[test]
    fn a_read_in_a_loop_that_the_loop_reads_again_dups() {
        let read = tuple(vec![local(0)]);
        let body = e(
            Ty::Unit,
            ExprKind::While {
                cond: Box::new(e(Ty::Bool, ExprKind::Bool(true))),
                body: Box::new(block(vec![expr_stmt(read)], None)),
            },
        );
        let plan = RcPlan::for_body(&body, 1, 1, &[]);
        let ExprKind::While { body, .. } = &body.kind else { unreachable!() };
        let ExprKind::Block { stmts, .. } = &body.kind else { unreachable!() };
        let Stmt::Expr(read) = &stmts[0] else { unreachable!() };
        let ExprKind::Tuple(items) = &read.kind else { unreachable!() };
        assert_eq!(reads(&plan, items), vec![Read::Dup]);
    }

    /// A read in a loop whose slot is read after the loop duplicates in the loop, and moves after it.
    #[test]
    fn a_read_inside_a_loop_dups_when_the_slot_is_read_after_it() {
        let inside = tuple(vec![local(0)]);
        let body = block(
            vec![expr_stmt(e(
                Ty::Unit,
                ExprKind::While {
                    cond: Box::new(e(Ty::Bool, ExprKind::Bool(false))),
                    body: Box::new(block(vec![expr_stmt(inside)], None)),
                },
            ))],
            Some(local(0)),
        );
        let plan = RcPlan::for_body(&body, 1, 1, &[]);
        let ExprKind::Block { stmts, tail: Some(tail) } = &body.kind else { unreachable!() };
        let Stmt::Expr(while_) = &stmts[0] else { unreachable!() };
        let ExprKind::While { body: loop_body, .. } = &while_.kind else { unreachable!() };
        let ExprKind::Block { stmts: inner, .. } = &loop_body.kind else { unreachable!() };
        let Stmt::Expr(read) = &inner[0] else { unreachable!() };
        let ExprKind::Tuple(items) = &read.kind else { unreachable!() };
        assert_eq!(reads(&plan, items), vec![Read::Dup]);
        assert_eq!(plan.read(tail), Read::Move);
    }

    /// A read in a loop, before the slot is assigned again in the same iteration, moves: the next iteration starts
    /// with the assignment.
    #[test]
    fn a_read_in_a_loop_before_the_slot_is_reassigned_moves() {
        let body = e(
            Ty::Unit,
            ExprKind::While {
                cond: Box::new(e(Ty::Bool, ExprKind::Bool(true))),
                body: Box::new(block(
                    vec![expr_stmt(tuple(vec![local(0)])), Stmt::Assign { slot: 0, value: text() }],
                    None,
                )),
            },
        );
        let plan = RcPlan::for_body(&body, 1, 1, &[]);
        let ExprKind::While { body, .. } = &body.kind else { unreachable!() };
        let ExprKind::Block { stmts, .. } = &body.kind else { unreachable!() };
        let Stmt::Expr(read) = &stmts[0] else { unreachable!() };
        let ExprKind::Tuple(items) = &read.kind else { unreachable!() };
        assert_eq!(reads(&plan, items), vec![Read::Move]);
    }

    /// `break` goes to the loop's exit: a read that the code after the loop needs is `Dup` before the `break`.
    #[test]
    fn a_break_keeps_the_slots_the_code_after_the_loop_reads() {
        let before_break = tuple(vec![local(0)]);
        let body = block(
            vec![expr_stmt(e(
                Ty::Unit,
                ExprKind::While {
                    cond: Box::new(e(Ty::Bool, ExprKind::Bool(true))),
                    body: Box::new(block(vec![expr_stmt(before_break), Stmt::Break], None)),
                },
            ))],
            Some(local(0)),
        );
        let plan = RcPlan::for_body(&body, 1, 1, &[]);
        let ExprKind::Block { stmts, .. } = &body.kind else { unreachable!() };
        let Stmt::Expr(while_) = &stmts[0] else { unreachable!() };
        let ExprKind::While { body: loop_body, .. } = &while_.kind else { unreachable!() };
        let ExprKind::Block { stmts: inner, .. } = &loop_body.kind else { unreachable!() };
        let Stmt::Expr(read) = &inner[0] else { unreachable!() };
        let ExprKind::Tuple(items) = &read.kind else { unreachable!() };
        assert_eq!(reads(&plan, items), vec![Read::Dup]);
    }

    /// The operands of `&&` are comparisons, so both reads of the slot are borrows: neither moves the slot, and the
    /// right operand (which may not run) does not change what the left one reads.
    #[test]
    fn the_operands_of_and_are_borrowed_when_they_are_comparisons() {
        let lhs = comparison(local(0), text());
        let rhs = comparison(local(0), text());
        let body = e(Ty::Bool, ExprKind::Binary { op: BinOp::And, lhs: Box::new(lhs), rhs: Box::new(rhs) });
        let plan = RcPlan::for_body(&body, 1, 1, &[]);
        let ExprKind::Binary { lhs, rhs, .. } = &body.kind else { unreachable!() };
        let ExprKind::Binary { lhs: left_read, .. } = &lhs.kind else { unreachable!() };
        let ExprKind::Binary { lhs: right_read, .. } = &rhs.kind else { unreachable!() };
        assert_eq!(plan.read(left_read), Read::Borrow);
        assert_eq!(plan.read(right_read), Read::Borrow);
    }

    /// A `match` on a local whose arm reads the local again: the scrutinee is borrowed (its words serve the arms), so
    /// the arm's read duplicates (the arms are in the scope of the borrow).
    #[test]
    fn a_match_scrutinee_is_borrowed_and_an_arm_reading_the_slot_dups() {
        let body = e(
            Ty::Str,
            ExprKind::Match {
                scrutinee: Box::new(local(1)),
                arms: vec![Arm { pat: MatchPat::Wild, guard: None, body: local(1) }],
            },
        );
        let plan = RcPlan::for_body(&body, 2, 2, &[]);
        let ExprKind::Match { scrutinee, arms } = &body.kind else { unreachable!() };
        assert_eq!(plan.read(scrutinee), Read::Borrow);
        assert_eq!(plan.read(&arms[0].body), Read::Dup);
    }

    /// A field projection looks at its base: the base is borrowed, not moved.
    #[test]
    fn a_field_base_read_is_borrowed() {
        let body = e(Ty::Int, ExprKind::Field { base: Box::new(local(0)), label: "x".into() });
        let plan = RcPlan::for_body(&body, 1, 1, &[]);
        let ExprKind::Field { base, .. } = &body.kind else { unreachable!() };
        assert_eq!(plan.read(base), Read::Borrow);
    }

    /// Both operands of a comparison are borrowed: a comparison never moves its operands.
    #[test]
    fn both_operands_of_a_comparison_are_borrowed() {
        let body = comparison(local(0), local(0));
        let plan = RcPlan::for_body(&body, 1, 1, &[]);
        let ExprKind::Binary { lhs, rhs, .. } = &body.kind else { unreachable!() };
        assert_eq!(plan.read(lhs), Read::Borrow);
        assert_eq!(plan.read(rhs), Read::Borrow);
    }

    /// A borrowed operand keeps its slot for the operands after it: a later operand that reads the slot duplicates.
    #[test]
    fn a_read_after_a_borrowed_operand_of_the_same_comparison_dups() {
        let body = comparison(local(0), tuple(vec![local(0)]));
        let plan = RcPlan::for_body(&body, 1, 1, &[]);
        let ExprKind::Binary { lhs, rhs, .. } = &body.kind else { unreachable!() };
        let ExprKind::Tuple(items) = &rhs.kind else { unreachable!() };
        assert_eq!(plan.read(lhs), Read::Borrow);
        assert_eq!(plan.read(&items[0]), Read::Dup);
    }

    /// A borrowed operand whose slot a later operand assigns is not borrowed: the assignment would release the words the
    /// comparison still looks at, so the read duplicates.
    #[test]
    fn a_borrowed_operand_dups_when_a_later_operand_assigns_its_slot() {
        let assigning = e(
            Ty::Str,
            ExprKind::Block { stmts: vec![Stmt::Assign { slot: 0, value: text() }], tail: Some(Box::new(text())) },
        );
        let body = comparison(local(0), assigning);
        let plan = RcPlan::for_body(&body, 1, 1, &[]);
        let ExprKind::Binary { lhs, .. } = &body.kind else { unreachable!() };
        assert_eq!(plan.read(lhs), Read::Dup);
    }

    /// A record update of a local whose field reads the local: the field reads dup, and the base moves.
    #[test]
    fn a_record_update_moves_its_base_and_dups_the_field_reads() {
        let field_read = e(Ty::Int, ExprKind::Field { base: Box::new(local(0)), label: "x".into() });
        let update =
            e(Ty::Str, ExprKind::RecordUpdate { base: Box::new(local(0)), fields: vec![("x".into(), field_read)] });
        let body = block(vec![Stmt::Assign { slot: 0, value: update }], None);
        let plan = RcPlan::for_body(&body, 1, 1, &[]);
        let ExprKind::Block { stmts, .. } = &body.kind else { unreachable!() };
        let Stmt::Assign { value, .. } = &stmts[0] else { unreachable!() };
        let ExprKind::RecordUpdate { base, fields } = &value.kind else { unreachable!() };
        assert_eq!(plan.read(base), Read::Move);
        let ExprKind::Field { base: field_base, .. } = &fields[0].1.kind else { unreachable!() };
        assert_eq!(plan.read(field_base), Read::Borrow);
    }

    /// A kind the walk does not model keeps every slot live: the reads before it duplicate.
    #[test]
    fn a_read_before_an_unmodelled_kind_dups() {
        let body = tuple(vec![local(0), e(Ty::Element, ExprKind::Children(Vec::new()))]);
        let plan = RcPlan::for_body(&body, 1, 1, &[]);
        let ExprKind::Tuple(items) = &body.kind else { unreachable!() };
        assert_eq!(reads(&plan, &items[..1]), vec![Read::Dup]);
    }

    /// A call of instance `fid` with `args` (not a tail call unless `tail`).
    fn call(fid: usize, args: Vec<Expr>, tail: bool) -> Expr {
        let callee = e(Ty::Unit, ExprKind::Instance(fid));
        e(Ty::Str, ExprKind::Call { callee: Box::new(callee), args, tail })
    }

    /// A function of one counted parameter (slot 0) with `body`, as a function item.
    fn one_param(body: &Expr) -> FuncInfo<'_> {
        FuncInfo { body, slots: 2, params: 1, captures: &[], counted: vec![true], closure: false }
    }

    /// The signatures of the instances `funcs`, for the parameter of each.
    fn signatures(funcs: &[FuncInfo]) -> Vec<Vec<bool>> {
        borrow_signatures(funcs, &refuses)
    }

    /// A parameter that is only projected or compared is borrowed: the function never keeps it.
    #[test]
    fn a_parameter_that_is_only_projected_is_borrowed() {
        let body = e(Ty::Int, ExprKind::Field { base: Box::new(local(0)), label: "x".into() });
        assert_eq!(signatures(&[one_param(&body)]), vec![vec![true]]);
    }

    /// A parameter that is returned is owned: the caller's reference must be taken over.
    #[test]
    fn a_parameter_that_is_returned_is_owned() {
        let body = local(0);
        assert_eq!(signatures(&[one_param(&body)]), vec![vec![false]]);
    }

    /// A parameter stored into a new tuple is owned.
    #[test]
    fn a_parameter_stored_in_a_tuple_is_owned() {
        let body = tuple(vec![local(0)]);
        assert_eq!(signatures(&[one_param(&body)]), vec![vec![false]]);
    }

    /// A parameter passed to a borrowed parameter of a callee is borrowed too: the callee's signature is known (it is
    /// in an earlier component), and it does not keep the value.
    #[test]
    fn a_parameter_passed_to_a_borrowed_parameter_of_a_callee_is_borrowed() {
        let caller = call(1, vec![local(0)], false);
        let callee = e(Ty::Int, ExprKind::Field { base: Box::new(local(0)), label: "x".into() });
        assert_eq!(signatures(&[one_param(&caller), one_param(&callee)]), vec![vec![true], vec![true]]);
    }

    /// A parameter passed to an owned parameter of a callee is owned.
    #[test]
    fn a_parameter_passed_to_an_owned_parameter_of_a_callee_is_owned() {
        let caller = call(1, vec![local(0)], false);
        let callee = tuple(vec![local(0)]);
        assert_eq!(signatures(&[one_param(&caller), one_param(&callee)]), vec![vec![false], vec![false]]);
    }

    /// A parameter that the body assigns is owned: the assignment releases the old value, which the frame must own.
    #[test]
    fn an_assigned_parameter_is_owned() {
        let body = block(vec![Stmt::Assign { slot: 0, value: text() }], Some(text()));
        assert_eq!(signatures(&[one_param(&body)]), vec![vec![false]]);
    }

    /// An uncounted parameter is never borrowed.
    #[test]
    fn an_uncounted_parameter_is_not_borrowed() {
        let body = e(Ty::Int, ExprKind::Field { base: Box::new(local(0)), label: "x".into() });
        let func = FuncInfo { body: &body, slots: 2, params: 1, captures: &[], counted: vec![false], closure: false };
        assert_eq!(signatures(&[func]), vec![vec![false]]);
    }

    /// A closure entry's parameters are owned, whatever their use: its callers are closures and own their arguments.
    #[test]
    fn a_closure_parameter_is_owned() {
        let body = e(Ty::Int, ExprKind::Field { base: Box::new(local(0)), label: "x".into() });
        let func = FuncInfo { body: &body, slots: 2, params: 1, captures: &[], counted: vec![true], closure: true };
        assert_eq!(signatures(&[func]), vec![vec![false]]);
    }

    /// A self tail call that passes an owned local (a `let` of the frame) to the borrowed parameter makes that parameter
    /// owned: the frame releases its locals before the call, so the callee must own the value (ADR 0054, point 4).
    #[test]
    fn a_tail_call_in_a_component_with_an_owned_argument_makes_the_callee_parameter_owned() {
        let body = block(vec![Stmt::Let { slot: 1, value: text() }], Some(call(0, vec![local(1)], true)));
        let func = FuncInfo { body: &body, slots: 2, params: 1, captures: &[], counted: vec![true], closure: false };
        assert_eq!(signatures(&[func]), vec![vec![false]]);
    }

    /// A tail call into an earlier component with an owned argument does not change the callee: the caller makes a
    /// normal call and releases its locals after it (the lowering does this).
    #[test]
    fn a_tail_call_across_components_keeps_the_callee_parameter_borrowed() {
        let caller = block(vec![Stmt::Let { slot: 1, value: text() }], Some(call(1, vec![local(1)], true)));
        let callee = e(Ty::Int, ExprKind::Field { base: Box::new(local(0)), label: "x".into() });
        let sigs = signatures(&[one_param(&caller), one_param(&callee)]);
        assert_eq!(sigs[1], vec![true]);
    }

    /// A tail call that passes the caller's own borrowed parameter on keeps the callee's parameter borrowed: the value
    /// outlives the frame (it belongs to the caller's caller).
    #[test]
    fn a_tail_call_passing_a_borrowed_parameter_on_keeps_it_borrowed() {
        let caller = call(1, vec![local(0)], true);
        let callee = e(Ty::Int, ExprKind::Field { base: Box::new(local(0)), label: "x".into() });
        assert_eq!(signatures(&[one_param(&caller), one_param(&callee)]), vec![vec![true], vec![true]]);
    }

    /// A caller that passes its parameter to a callee which returns it is owned too: the ownership moves up the calls.
    #[test]
    fn ownership_moves_up_to_the_caller_through_a_returning_callee() {
        // f0(x) = f1(x), f1(x) = x: f1 is owned, so f0 is owned.
        let f0 = call(1, vec![local(0)], false);
        let f1 = block(vec![], Some(local(0)));
        assert_eq!(signatures(&[one_param(&f0), one_param(&f1)]), vec![vec![false], vec![false]]);
        // f0(x) = f1(x), f1(x) = x.field: f1 is borrowed, so f0 is borrowed.
        let g1 = e(Ty::Int, ExprKind::Field { base: Box::new(local(0)), label: "x".into() });
        let g0 = call(1, vec![local(0)], false);
        assert_eq!(signatures(&[one_param(&g0), one_param(&g1)]), vec![vec![true], vec![true]]);
    }

    /// A shape that accepts every constructor, and one that accepts none.
    fn fits(_: &Arm, _: &Ty, _: &Expr) -> bool {
        true
    }

    fn refuses(_: &Arm, _: &Ty, _: &Expr) -> bool {
        false
    }

    /// `match scrutinee { Variant(_) => value }` on the enum variant 1.
    fn one_arm_match(scrutinee: Expr, value: Expr) -> Expr {
        let arm =
            Arm { pat: MatchPat::Variant { enum_id: 0, tag: 1, args: vec![MatchPat::Wild] }, guard: None, body: value };
        e(Ty::Str, ExprKind::Match { scrutinee: Box::new(scrutinee), arms: vec![arm] })
    }

    /// A variant constructor (enum 0, variant 0) with `args`.
    fn variant_of(args: Vec<Expr>) -> Expr {
        e(Ty::Str, ExprKind::Variant { enum_id: 0, tag: 0, args })
    }

    /// The first arm of the `match` that `body` is (or whose block ends in).
    fn first_arm(body: &Expr) -> &Arm {
        match &body.kind {
            ExprKind::Match { arms, .. } => &arms[0],
            ExprKind::Block { stmts, .. } => match &stmts[0] {
                Stmt::Expr(m) => first_arm(m),
                _ => unreachable!("the test bodies start with the match"),
            },
            _ => unreachable!("the test bodies contain a match"),
        }
    }

    /// An arm whose scrutinee is dead after the match and which builds a constructor is a reuse arm (ADR 0054, 67-D point
    /// 3): the scrutinee is read as a move, and the arm names its constructor.
    #[test]
    fn a_dead_scrutinee_that_the_arm_rebuilds_as_a_constructor_is_a_reuse_arm() {
        let body = one_arm_match(local(0), variant_of(vec![text()]));
        let plan = RcPlan::for_body_with(&body, 1, 1, &[], &[false], &[], &fits);
        let arm = first_arm(&body);
        let ExprKind::Match { scrutinee, .. } = &body.kind else { unreachable!() };
        assert_eq!(plan.reuse_of(arm), Some(addr_of(&arm.body)));
        assert_eq!(plan.read(scrutinee), Read::Move);
    }

    /// An arm that reads the scrutinee's slot is not a reuse arm: the slot is still needed.
    #[test]
    fn an_arm_that_reads_the_scrutinee_is_not_a_reuse_arm() {
        let body = one_arm_match(local(0), variant_of(vec![local(0)]));
        let plan = RcPlan::for_body_with(&body, 1, 1, &[], &[false], &[], &fits);
        assert_eq!(plan.reuse_of(first_arm(&body)), None);
    }

    /// A scrutinee read after the match is not dead: no arm reuses it.
    #[test]
    fn a_scrutinee_read_after_the_match_is_not_a_reuse_arm() {
        let matched = one_arm_match(local(0), variant_of(vec![text()]));
        let body = block(vec![expr_stmt(matched)], Some(local(0)));
        let plan = RcPlan::for_body_with(&body, 1, 1, &[], &[false], &[], &fits);
        assert_eq!(plan.reuse_of(first_arm(&body)), None);
    }

    /// An arm whose value is not a constructor (here an int-less string) is not a reuse arm.
    #[test]
    fn an_arm_whose_value_is_not_a_constructor_is_not_a_reuse_arm() {
        let body = one_arm_match(local(0), text());
        let plan = RcPlan::for_body_with(&body, 1, 1, &[], &[false], &[], &fits);
        assert_eq!(plan.reuse_of(first_arm(&body)), None);
    }

    /// The shape oracle decides: an arm whose objects differ in size is not a reuse arm.
    #[test]
    fn an_arm_the_shape_refuses_is_not_a_reuse_arm() {
        let body = one_arm_match(local(0), variant_of(vec![text()]));
        let plan = RcPlan::for_body_with(&body, 1, 1, &[], &[false], &[], &refuses);
        assert_eq!(plan.reuse_of(first_arm(&body)), None);
    }

    /// A parameter that is the scrutinee of a reuse arm is owned (ADR 0054, 67-D point 3): the arm takes its object. Without
    /// the reuse arm the same parameter is only looked at, and it is borrowed.
    #[test]
    fn a_parameter_scrutinized_by_a_reuse_arm_is_owned() {
        let body = one_arm_match(local(0), variant_of(vec![text()]));
        assert_eq!(borrow_signatures(&[one_param(&body)], &fits), vec![vec![false]]);
        assert_eq!(borrow_signatures(&[one_param(&body)], &refuses), vec![vec![true]]);
    }
}
