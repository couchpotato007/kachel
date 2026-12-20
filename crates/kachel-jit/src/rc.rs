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

use kachel_ir::{runs_on_words, Arm, BinOp, Expr, ExprKind, PathStep, Stmt, StrPart};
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

/// The reads of one body, by the address of the `Expr` that reads.
#[derive(Debug, Default)]
pub(crate) struct RcPlan {
    reads: HashMap<usize, Read>,
    /// The slots the frame owns, in slot order: the counted words of these are released when the function leaves.
    owned: Vec<usize>,
}

/// The slots of a frame (indexed by slot) that a set of live slots holds.
type Live = Vec<bool>;

impl RcPlan {
    /// The plan of `body`, the body of a function with `slots` local slots, of which the first `params` are its
    /// parameters, and whose captured slots are `captures` (a lambda's; empty for a function item).
    pub(crate) fn for_body(body: &Expr, slots: usize, params: usize, captures: &[usize]) -> RcPlan {
        let mut owned = vec![false; slots];
        for flag in owned.iter_mut().take(params) {
            *flag = true;
        }
        mark_lets(body, &mut owned);
        for &slot in captures {
            if let Some(flag) = owned.get_mut(slot) {
                *flag = false;
            }
        }
        let owned_slots = owned.iter().enumerate().filter(|(_, flag)| **flag).map(|(slot, _)| slot).collect();
        let mut analysis = Analysis { owned, slots, reads: HashMap::new(), loops: Vec::new() };
        analysis.live(body, vec![false; slots]);
        RcPlan { reads: analysis.reads, owned: owned_slots }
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
                    Stmt::Assign { value, .. } | Stmt::WriteState { value, .. } | Stmt::Update { value, .. } | Stmt::Return(value) => {
                        mark_lets(value, owned)
                    }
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
        ExprKind::Native { args, .. } | ExprKind::InterpCall { args, .. } => args.iter().collect(),
        ExprKind::Tuple(items) | ExprKind::Array(items) => items.iter().collect(),
        ExprKind::Variant { args, .. } => args.iter().collect(),
        ExprKind::Call { callee, args, .. } => std::iter::once(&**callee).chain(args.iter()).collect(),
        ExprKind::Index { base, index } => vec![&**base, &**index],
        ExprKind::Record(fields) => fields.iter().map(|(_, x)| x).collect(),
        ExprKind::RecordUpdate { base, fields } => std::iter::once(&**base).chain(fields.iter().map(|(_, x)| x)).collect(),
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
pub(crate) fn fields_first(base: &Expr, fields: &[(std::rc::Rc<str>, Expr)]) -> bool {
    matches!(base.kind, ExprKind::Local(s) if !fields.iter().any(|(_, x)| writes(x, s)))
}

/// Whether the statements of `e` assign slot `slot` (a `let`, an assignment, an update or a state write), anywhere in
/// `e`. Conservative: a kind the walk does not model counts as writing.
fn writes(e: &Expr, slot: usize) -> bool {
    match &e.kind {
        ExprKind::Block { stmts, tail } => {
            stmts.iter().any(|stmt| match stmt {
                Stmt::Let { slot: s, value } | Stmt::Assign { slot: s, value } | Stmt::WriteState { slot: s, value, .. } => {
                    *s == slot || writes(value, slot)
                }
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

/// The live slots of a loop being analysed: where `break` and `continue` go.
struct LoopCtx {
    exit: Live,
    header: Live,
}

struct Analysis {
    /// The slots the frame owns (`mark_lets`, the parameters; not the captures).
    owned: Vec<bool>,
    slots: usize,
    reads: HashMap<usize, Read>,
    loops: Vec<LoopCtx>,
}

fn union(a: &mut Live, b: &Live) {
    for (x, y) in a.iter_mut().zip(b) {
        *x |= *y;
    }
}

impl Analysis {
    fn all(&self) -> Live {
        vec![true; self.slots]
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
                self.reads.insert(addr(e), read);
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
            ExprKind::Binary { op: BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge, lhs, rhs } => {
                self.consumer(&[(lhs, true), (rhs, true)], after)
            }
            ExprKind::Native { args, .. } => {
                let items: Vec<(&Expr, bool)> = args.iter().map(|a| (a, true)).collect();
                self.consumer(&items, after)
            }
            ExprKind::Call { callee, args, .. } if matches!(callee.kind, ExprKind::Builtin(b) if runs_on_words(b)) => {
                let items: Vec<(&Expr, bool)> = args.iter().map(|a| (a, true)).collect();
                self.consumer(&items, after)
            }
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
                        self.reads.insert(addr(scrutinee), Read::Borrow);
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
                    self.reads.insert(addr(item), kind);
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
        Expr { ty, span: span_of("", 0..0), kind }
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
            ExprKind::If { cond: Box::new(e(Ty::Bool, ExprKind::Bool(true))), then: Box::new(local(0)), els: Box::new(local(0)) },
        );
        let plan = RcPlan::for_body(&body, 1, 1, &[]);
        let ExprKind::If { then, els, .. } = &body.kind else { unreachable!() };
        assert_eq!(plan.read(then), Read::Move);
        assert_eq!(plan.read(els), Read::Move);
    }

    /// A read before an assignment to the slot is a last use: the assignment redefines the slot.
    #[test]
    fn a_read_before_an_assignment_to_its_slot_moves() {
        let body = block(
            vec![expr_stmt(tuple(vec![local(0)])), Stmt::Assign { slot: 0, value: text() }],
            None,
        );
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
        let update = e(
            Ty::Str,
            ExprKind::RecordUpdate { base: Box::new(local(0)), fields: vec![("x".into(), field_read)] },
        );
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
}
