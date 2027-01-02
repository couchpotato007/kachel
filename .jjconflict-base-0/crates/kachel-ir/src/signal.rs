//! The signal runtime (SPEC 10.2, ADR 0009, ADR 0024): cells, memos and bindings with runtime dependency tracking.
//!
//! The runtime does not know the interpreter. A computation is a closure that gets the runtime handle and a context
//! [`Host`] (the interpreter) and returns a value or an error. A cell holds a value written by a handler. A memo is
//! recomputed when something it read changed, and its dependents only when its value really changed (its `eq` says
//! so). A binding is a memo whose changes `flush` reports, so that the owner of the property can be updated.
//!
//! Propagation is glitch-free: a read of a stale node first brings it up to date, and `flush` refreshes the nodes that
//! a write marked, in ascending height order, so every node runs at most once per flush and after its dependencies.

use std::cell::RefCell;
use std::rc::Rc;

use kachel_diag::Span;

/// A node of a runtime: an index into its slots and the generation of that slot, so that a released id stays dead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeId {
    index: u32,
    generation: u32,
}

impl NodeId {
    /// The id as one word: a signal handle of the runtime layout (`Ty::Signal`, ADR 0036 "Signals and UI").
    pub fn to_word(self) -> u64 {
        (u64::from(self.generation) << 32) | u64::from(self.index)
    }

    /// The id of a signal handle word (see `to_word`).
    pub fn from_word(word: u64) -> NodeId {
        NodeId { index: word as u32, generation: (word >> 32) as u32 }
    }
}

/// Decides whether a new value equals the old one, for the equality cut-off of memos and bindings.
pub type EqFn<V> = Rc<dyn Fn(&V, &V) -> bool>;

/// A write in a computation (a binding or `derived` value) would change state: the error of E0510.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forbidden {
    /// What is written, e.g. `state count`.
    pub what: String,
    /// The location of the write.
    pub write: Span,
    /// The location of the innermost computation that does the write.
    pub origin: Span,
}

/// The context a computation runs in: the interpreter, which runs the closures of the computations it makes (a binding
/// evaluates a closure of the program). The runtime only passes it on.
pub trait Host<V, E> {
    /// Runs a closure of no parameters, the thunk of a computation, and gives its value or its error.
    fn run_thunk(&mut self, thunk: &V, span: Span) -> Result<V, E>;

    /// Runs the thunk as a computation of `owner`, the scope that owns the signal it makes (ADR 0025): a source that the
    /// thunk opens belongs to that scope. Other hosts ignore the owner.
    fn run_thunk_in(&mut self, owner: usize, thunk: &V, span: Span) -> Result<V, E> {
        let _ = owner;
        self.run_thunk(thunk, span)
    }
}

type ComputeFn<V, E> = Rc<dyn Fn(&Signals<V, E>, &mut dyn Host<V, E>) -> Result<V, E>>;

/// A handle to a runtime. Cloning it shares the runtime. `E` is the error a
/// computation can end with (a panic of the interpreter).
pub struct Signals<V, E> {
    inner: Rc<RefCell<Store<V, E>>>,
}

impl<V, E> Clone for Signals<V, E> {
    fn clone(&self) -> Self {
        Signals { inner: Rc::clone(&self.inner) }
    }
}

/// The state of a computed node: clean, maybe changed (a dependency may have changed), or dirty (a dependency did).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum State {
    Clean,
    Check,
    Dirty,
}

enum Kind<V, E> {
    Cell,
    Computed { compute: ComputeFn<V, E>, eq: Option<EqFn<V>>, binding: bool, origin: Span },
}

struct Node<V, E> {
    /// The outcome of the last run: a value or an error. `None` only while a computed node runs for the first time.
    outcome: Option<Result<V, E>>,
    /// Bumped whenever the outcome changes, so that dependents can tell whether to run again.
    version: u64,
    state: State,
    /// One more than the highest height of the dependencies (cells are 0).
    height: u32,
    /// The dependencies read by the last run, with the version each had then.
    deps: Vec<(NodeId, u64)>,
    dependents: Vec<NodeId>,
    /// A released cell or memo is a tombstone (ADR 0024): it keeps its last value, its slot is not reused, and it is not
    /// live.
    released: bool,
    kind: Kind<V, E>,
}

struct Slot<V, E> {
    generation: u32,
    node: Option<Node<V, E>>,
}

/// The node table of a runtime.
struct Store<V, E> {
    slots: Vec<Slot<V, E>>,
    free: Vec<u32>,
    /// The nodes that may have to be refreshed by `flush`.
    queue: Vec<NodeId>,
    /// Identifies this runtime in the tracking stack.
    rt: usize,
    /// While a transaction runs (ADR 0031): the cells written so far, each with the value it had before the write.
    journal: Option<Vec<(NodeId, V)>>,
}

impl<V, E> Store<V, E> {
    fn node(&self, id: NodeId) -> Option<&Node<V, E>> {
        let slot = self.slots.get(id.index as usize)?;
        if slot.generation != id.generation {
            return None;
        }
        slot.node.as_ref()
    }

    fn node_mut(&mut self, id: NodeId) -> Option<&mut Node<V, E>> {
        let slot = self.slots.get_mut(id.index as usize)?;
        if slot.generation != id.generation {
            return None;
        }
        slot.node.as_mut()
    }
}

/// One computation in progress: the reads it makes, with the version of each.
struct Frame {
    rt: usize,
    origin: Span,
    deps: Vec<(NodeId, u64)>,
}

thread_local! {
    static FRAMES: RefCell<Vec<Frame>> = const { RefCell::new(Vec::new()) };
}

static NEXT_RUNTIME: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Raises the heights of the dependents of `id` above its own, after it got higher.
fn raise<V, E>(st: &mut Store<V, E>, id: NodeId) {
    let Some(h) = st.node(id).map(|n| n.height) else {
        return;
    };
    let dependents = st.node(id).map(|n| n.dependents.clone()).unwrap_or_default();
    for d in dependents {
        let mut lifted = false;
        if let Some(n) = st.node_mut(d) {
            if n.height <= h {
                n.height = h + 1;
                lifted = true;
            }
        }
        if lifted {
            raise(st, d);
        }
    }
}

/// Marks `id` as `s` (at least) and, when it was clean, queues it and marks its dependents as `Check`.
fn mark<V, E>(st: &mut Store<V, E>, id: NodeId, s: State) {
    let (was_clean, dependents) = {
        let Some(n) = st.node_mut(id) else {
            return;
        };
        if n.state >= s {
            return;
        }
        let was_clean = n.state == State::Clean;
        n.state = s;
        (was_clean, if was_clean { n.dependents.clone() } else { Vec::new() })
    };
    if was_clean {
        st.queue.push(id);
        for d in dependents {
            mark(st, d, State::Check);
        }
    }
}

impl<V: Clone + 'static, E: Clone + 'static> Signals<V, E> {
    /// A new, empty runtime.
    pub fn new() -> Self {
        let rt = NEXT_RUNTIME.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Signals {
            inner: Rc::new(RefCell::new(Store {
                slots: Vec::new(),
                free: Vec::new(),
                queue: Vec::new(),
                rt,
                journal: None,
            })),
        }
    }

    fn rt_id(&self) -> usize {
        self.inner.borrow().rt
    }

    fn alloc(&self, kind: Kind<V, E>, outcome: Option<Result<V, E>>, state: State) -> NodeId {
        let mut st = self.inner.borrow_mut();
        let node = Node {
            outcome,
            version: 0,
            state,
            height: 0,
            deps: Vec::new(),
            dependents: Vec::new(),
            released: false,
            kind,
        };
        if let Some(index) = st.free.pop() {
            let slot = &mut st.slots[index as usize];
            slot.node = Some(node);
            NodeId { index, generation: slot.generation }
        } else {
            let index = st.slots.len() as u32;
            st.slots.push(Slot { generation: 0, node: Some(node) });
            NodeId { index, generation: 0 }
        }
    }

    /// A cell holding `value`. Only `write` changes it.
    pub fn cell(&self, value: V) -> NodeId {
        self.alloc(Kind::Cell, Some(Ok(value)), State::Clean)
    }

    /// A memo: computed now, and again when something it read changed. `eq` cuts propagation off when the new value
    /// equals the old one.
    pub fn memo(
        &self,
        cx: &mut dyn Host<V, E>,
        origin: Span,
        eq: Option<EqFn<V>>,
        compute: impl Fn(&Signals<V, E>, &mut dyn Host<V, E>) -> Result<V, E> + 'static,
    ) -> NodeId {
        self.computed(cx, origin, eq, compute, false)
    }

    /// A binding: like a memo, but `flush` reports the bindings whose outcome changed.
    pub fn binding(
        &self,
        cx: &mut dyn Host<V, E>,
        origin: Span,
        eq: Option<EqFn<V>>,
        compute: impl Fn(&Signals<V, E>, &mut dyn Host<V, E>) -> Result<V, E> + 'static,
    ) -> NodeId {
        self.computed(cx, origin, eq, compute, true)
    }

    fn computed(
        &self,
        cx: &mut dyn Host<V, E>,
        origin: Span,
        eq: Option<EqFn<V>>,
        compute: impl Fn(&Signals<V, E>, &mut dyn Host<V, E>) -> Result<V, E> + 'static,
        binding: bool,
    ) -> NodeId {
        let compute: ComputeFn<V, E> = Rc::new(compute);
        let id = self.alloc(Kind::Computed { compute, eq, binding, origin }, None, State::Dirty);
        self.rerun(cx, id);
        id
    }

    fn version(&self, id: NodeId) -> u64 {
        self.inner.borrow().node(id).map_or(0, |n| n.version)
    }

    fn is_binding(&self, id: NodeId) -> bool {
        matches!(self.inner.borrow().node(id).map(|n| &n.kind), Some(Kind::Computed { binding: true, .. }))
    }

    /// Brings a computed node up to date: runs it if a dependency changed, and otherwise makes it clean.
    fn refresh(&self, cx: &mut dyn Host<V, E>, id: NodeId) {
        let (state, deps) = {
            let st = self.inner.borrow();
            let Some(n) = st.node(id) else {
                return;
            };
            if !matches!(n.kind, Kind::Computed { .. }) || n.state == State::Clean {
                return;
            }
            (n.state, n.deps.clone())
        };
        if state == State::Check {
            let mut changed = false;
            for (dep, seen) in deps {
                self.refresh(cx, dep);
                if self.version(dep) != seen {
                    changed = true;
                    break;
                }
            }
            if !changed {
                if let Some(n) = self.inner.borrow_mut().node_mut(id) {
                    n.state = State::Clean;
                }
                return;
            }
        }
        self.rerun(cx, id);
    }

    /// Runs a computed node with dependency tracking, relinks its dependencies and stores the outcome. Returns whether
    /// the outcome changed.
    fn rerun(&self, cx: &mut dyn Host<V, E>, id: NodeId) -> bool {
        let (compute, eq, origin) = {
            let mut st = self.inner.borrow_mut();
            let Some(n) = st.node_mut(id) else {
                return false;
            };
            n.state = State::Clean;
            match &n.kind {
                Kind::Computed { compute, eq, origin, .. } => (compute.clone(), eq.clone(), *origin),
                Kind::Cell => unreachable!("cells are not computed"),
            }
        };
        let rt = self.rt_id();
        FRAMES.with(|f| f.borrow_mut().push(Frame { rt, origin, deps: Vec::new() }));
        let new = compute(self, cx);
        let frame = FRAMES.with(|f| f.borrow_mut().pop()).expect("the frame pushed for this run");

        let mut st = self.inner.borrow_mut();
        let old_deps = match st.node_mut(id) {
            Some(n) => std::mem::take(&mut n.deps),
            None => return false,
        };
        for (dep, _) in old_deps {
            if let Some(d) = st.node_mut(dep) {
                d.dependents.retain(|x| *x != id);
            }
        }
        let mut height = 0;
        for (dep, _) in &frame.deps {
            if let Some(d) = st.node_mut(*dep) {
                if !d.dependents.contains(&id) {
                    d.dependents.push(id);
                }
                height = height.max(d.height + 1);
            }
        }
        let n = st.node_mut(id).expect("the node runs");
        n.deps = frame.deps;
        n.height = height;
        let changed = match (&n.outcome, &eq, &new) {
            (Some(Ok(old)), Some(same), Ok(new)) => !same(old, new),
            _ => true,
        };
        if changed {
            n.outcome = Some(new);
            n.version += 1;
        }
        raise(&mut st, id);
        changed
    }

    fn is_released(&self, id: NodeId) -> bool {
        self.inner.borrow().node(id).is_some_and(|n| n.released)
    }

    fn track(&self, id: NodeId, version: u64) {
        if self.is_released(id) {
            return;
        }
        let rt = self.rt_id();
        FRAMES.with(|f| {
            if let Some(top) = f.borrow_mut().last_mut() {
                if top.rt == rt && !top.deps.iter().any(|(d, _)| *d == id) {
                    top.deps.push((id, version));
                }
            }
        });
    }

    fn outcome(&self, id: NodeId) -> Result<V, E> {
        let st = self.inner.borrow();
        let n = st.node(id).expect("a live node");
        n.outcome.clone().expect("a computed node has an outcome")
    }

    /// The value of a node. Inside a computation the node becomes a dependency. A stale computed node is brought up
    /// to date first, so a read after a write sees the new derived values. An error of the node is returned as is.
    pub fn read(&self, cx: &mut dyn Host<V, E>, id: NodeId) -> Result<V, E> {
        self.refresh(cx, id);
        let version = self.version(id);
        self.track(id, version);
        self.outcome(id)
    }

    /// The value of a node, as `read` does, but without becoming a dependency.
    pub fn read_untracked(&self, cx: &mut dyn Host<V, E>, id: NodeId) -> Result<V, E> {
        self.refresh(cx, id);
        self.outcome(id)
    }

    /// The outcome stored for a node, without refreshing it.
    pub fn peek(&self, id: NodeId) -> Result<V, E> {
        self.outcome(id)
    }

    /// Stores a new value in a cell. Its dependents are marked stale; they run at the next `flush`.
    /// A write to a released cell is ignored (ADR 0024).
    pub fn write(&self, id: NodeId, value: V) {
        let mut st = self.inner.borrow_mut();
        if st.node(id).is_some_and(|n| n.released) {
            return;
        }
        if st.journal.is_some() {
            let old = match &st.node(id).expect("write to a live cell").outcome {
                Some(Ok(old)) => old.clone(),
                _ => unreachable!("a cell holds a value"),
            };
            st.journal.as_mut().expect("the journal is on").push((id, old));
        }
        let dependents = {
            let n = st.node_mut(id).expect("write to a live cell");
            assert!(matches!(n.kind, Kind::Cell), "only cells are written");
            n.outcome = Some(Ok(value));
            n.version += 1;
            n.dependents.clone()
        };
        for d in dependents {
            mark(&mut st, d, State::Check);
        }
    }

    /// Marks every live memo and binding stale, so that the next `flush` runs it again: for a change that the signals do not
    /// see, such as the zone of the system (ADR 0025, amended for M17). The cells keep their values.
    pub fn mark_all(&self) {
        let mut st = self.inner.borrow_mut();
        let computed: Vec<NodeId> = st
            .slots
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| {
                let node = slot.node.as_ref()?;
                let live = !node.released && matches!(node.kind, Kind::Computed { .. });
                live.then_some(NodeId { index: index as u32, generation: slot.generation })
            })
            .collect();
        for id in computed {
            mark(&mut st, id, State::Dirty);
        }
    }

    /// Starts a transaction (ADR 0031): the writes to cells are logged until `commit_journal` or `rollback_journal`.
    pub fn begin_journal(&self) {
        self.inner.borrow_mut().journal = Some(Vec::new());
    }

    /// Ends the transaction; its writes stay.
    pub fn commit_journal(&self) {
        self.inner.borrow_mut().journal = None;
    }

    /// Ends the transaction and undoes its writes, the latest first: each cell gets the value it had before. The
    /// undoing writes are not logged; the readers of the cells run at the next `flush`, as after any write.
    pub fn rollback_journal(&self) {
        let entries = self.inner.borrow_mut().journal.take().unwrap_or_default();
        for (id, old) in entries.into_iter().rev() {
            if self.is_live(id) {
                self.write(id, old);
            }
        }
    }

    /// Refreshes the stale computed nodes, the lowest first, each at most once. Returns the bindings whose outcome
    /// changed, in the order they ran.
    pub fn flush(&self, cx: &mut dyn Host<V, E>) -> Vec<NodeId> {
        let mut changed = Vec::new();
        loop {
            let next = {
                let mut st = self.inner.borrow_mut();
                let queue = std::mem::take(&mut st.queue);
                let mut stale: Vec<NodeId> =
                    queue.into_iter().filter(|id| st.node(*id).is_some_and(|n| n.state != State::Clean)).collect();
                let best = stale
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, id)| st.node(**id).map_or(u32::MAX, |n| n.height))
                    .map(|(i, _)| i);
                match best {
                    Some(i) => {
                        let id = stale.swap_remove(i);
                        st.queue = stale;
                        Some(id)
                    }
                    None => None,
                }
            };
            let Some(id) = next else {
                break;
            };
            let before = self.version(id);
            self.refresh(cx, id);
            if self.is_binding(id) && self.version(id) != before {
                changed.push(id);
            }
        }
        changed
    }

    /// Destroys nodes, e.g. the nodes of a scope that is gone. A released id is no longer live. A released cell or
    /// memo becomes a tombstone that keeps its last value, so that a late reader (a timer) does not crash (ADR 0024).
    pub fn release(&self, ids: &[NodeId]) {
        let mut st = self.inner.borrow_mut();
        for &id in ids {
            let Some(node) = st.node_mut(id) else {
                continue;
            };
            if node.released {
                continue;
            }
            let (deps, dependents) = if !matches!(node.kind, Kind::Computed { binding: true, .. }) {
                node.released = true;
                // A `derived` value keeps its last outcome as a cell does: its computation is dropped, not run again.
                node.kind = Kind::Cell;
                node.state = State::Clean;
                (std::mem::take(&mut node.deps), std::mem::take(&mut node.dependents))
            } else {
                let slot = &mut st.slots[id.index as usize];
                let node = slot.node.take().expect("the node was found above");
                slot.generation += 1;
                st.free.push(id.index);
                (node.deps, node.dependents)
            };
            for (dep, _) in deps {
                if let Some(d) = st.node_mut(dep) {
                    d.dependents.retain(|x| *x != id);
                }
            }
            for d in dependents {
                if let Some(n) = st.node_mut(d) {
                    n.deps.retain(|(x, _)| *x != id);
                }
            }
        }
    }

    /// The number of live nodes (released cells are not counted).
    pub fn live_count(&self) -> usize {
        self.inner.borrow().slots.iter().filter(|s| s.node.as_ref().is_some_and(|n| !n.released)).count()
    }

    /// Whether a node is still alive.
    pub fn is_live(&self, id: NodeId) -> bool {
        self.inner.borrow().node(id).is_some_and(|n| !n.released)
    }

    /// The dependencies a computed node read on its last run, in the order it read them.
    pub fn deps(&self, id: NodeId) -> Vec<NodeId> {
        self.inner.borrow().node(id).map(|n| n.deps.iter().map(|(d, _)| *d).collect()).unwrap_or_default()
    }
}

impl<V: Clone + 'static, E: Clone + 'static> Default for Signals<V, E> {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether a write of `what` at `write` is allowed here: not inside a binding or `derived` computation (E0510).
pub fn forbid_in_computation(what: &str, write: Span) -> Result<(), Forbidden> {
    FRAMES.with(|f| match f.borrow().last() {
        None => Ok(()),
        Some(top) => Err(Forbidden { what: what.to_string(), write, origin: top.origin }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    type Sig = Signals<i64, String>;

    /// The tests make no closures of the program, so their computations run no thunk.
    impl Host<i64, String> for () {
        fn run_thunk(&mut self, _thunk: &i64, _span: Span) -> Result<i64, String> {
            unreachable!("the tests run no thunk")
        }
    }

    fn span() -> Span {
        let at = kachel_diag::Pos { line: 1, col: 1 };
        Span { start: at, end: at }
    }

    /// A memo that reads `deps` and returns their sum plus `add`.
    fn sum_of(s: &Sig, cx: &mut (), origin: Span, deps: Vec<NodeId>, add: i64) -> NodeId {
        s.memo(cx, origin, None, move |sig, cx| {
            let mut total = add;
            for d in &deps {
                total += sig.read(cx, *d)?;
            }
            Ok(total)
        })
    }

    #[test]
    fn diamond_runs_each_node_once_and_in_topological_order() {
        let s: Sig = Signals::new();
        let cx = &mut ();
        let a = s.cell(1);
        let log: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
        let (lb, lc, ld) = (log.clone(), log.clone(), log.clone());
        let b = s.memo(cx, span(), None, move |sig, cx| {
            lb.borrow_mut().push("b");
            Ok(sig.read(cx, a)? + 1)
        });
        let c = s.memo(cx, span(), None, move |sig, cx| {
            lc.borrow_mut().push("c");
            Ok(sig.read(cx, a)? * 2)
        });
        let runs_d = Rc::new(Cell::new(0));
        let rd = runs_d.clone();
        let d = s.memo(cx, span(), None, move |sig, cx| {
            rd.set(rd.get() + 1);
            ld.borrow_mut().push("d");
            Ok(sig.read(cx, b)? + sig.read(cx, c)?)
        });
        assert_eq!(s.peek(d), Ok(2 + 2));
        log.borrow_mut().clear();
        runs_d.set(0);

        s.write(a, 5);
        s.flush(cx);

        assert_eq!(runs_d.get(), 1, "d runs exactly once per batch");
        assert_eq!(s.peek(d), Ok(6 + 10));
        let log = log.borrow();
        let pos = |name| log.iter().position(|n| *n == name).expect("ran");
        assert!(pos("b") < pos("d") && pos("c") < pos("d"), "d runs after b and c: {log:?}");
        assert_eq!(log.iter().filter(|n| **n == "b").count(), 1);
        assert_eq!(log.iter().filter(|n| **n == "c").count(), 1);
    }

    #[test]
    fn a_write_is_visible_to_reads_before_flush() {
        let s: Sig = Signals::new();
        let cx = &mut ();
        let a = s.cell(1);
        let twice = s.memo(cx, span(), None, move |sig, cx| Ok(sig.read(cx, a)? * 2));
        s.write(a, 7);
        assert_eq!(s.peek(a), Ok(7));
        assert_eq!(s.read_untracked(cx, twice), Ok(14), "a derived read before flush is up to date");
    }

    #[test]
    fn an_equal_memo_value_does_not_propagate() {
        let s: Sig = Signals::new();
        let cx = &mut ();
        let a = s.cell(1);
        let parity =
            s.memo(cx, span(), Some(Rc::new(|x: &i64, y: &i64| x == y)), move |sig, cx| Ok(sig.read(cx, a)? % 2));
        let runs = Rc::new(Cell::new(0));
        let r = runs.clone();
        let _b = s.binding(cx, span(), None, move |sig, cx| {
            r.set(r.get() + 1);
            sig.read(cx, parity)
        });
        assert_eq!(runs.get(), 1);
        s.write(a, 3);
        let changed = s.flush(cx);
        assert!(changed.is_empty(), "parity did not change, so the binding did not run again");
        assert_eq!(runs.get(), 1);
    }

    #[test]
    fn a_memo_without_eq_always_propagates() {
        let s: Sig = Signals::new();
        let cx = &mut ();
        let a = s.cell(1);
        let runs = Rc::new(Cell::new(0));
        let r = runs.clone();
        let _b = s.binding(cx, span(), None, move |sig, cx| {
            r.set(r.get() + 1);
            sig.read(cx, a)
        });
        s.write(a, 1);
        s.flush(cx);
        assert_eq!(runs.get(), 2, "a write of an equal value still runs the binding without eq");
    }

    #[test]
    fn flush_reports_the_bindings_whose_outcome_changed() {
        let s: Sig = Signals::new();
        let cx = &mut ();
        let a = s.cell(1);
        let b = s.binding(cx, span(), None, move |sig, cx| Ok(sig.read(cx, a)? + 10));
        let _c =
            s.binding(cx, span(), Some(Rc::new(|x: &i64, y: &i64| x == y)), move |sig, cx| Ok(sig.read(cx, a)? / 10));
        s.write(a, 2);
        assert_eq!(s.flush(cx), vec![b]);
        assert_eq!(s.peek(b), Ok(12));
    }

    #[test]
    fn an_error_is_returned_to_the_readers_of_a_node() {
        let s: Sig = Signals::new();
        let cx = &mut ();
        let a = s.cell(0);
        let inner = s.memo(cx, span(), None, move |sig, cx| {
            let v = sig.read(cx, a)?;
            if v == 0 {
                Err("boom".to_string())
            } else {
                Ok(v)
            }
        });
        let outer = s.binding(cx, span(), None, move |sig, cx| Ok(sig.read(cx, inner)? + 1));
        assert_eq!(s.peek(outer), Err("boom".to_string()));
        s.write(a, 4);
        assert_eq!(s.flush(cx), vec![outer]);
        assert_eq!(s.peek(outer), Ok(5));
    }

    #[test]
    fn releasing_a_scope_drops_its_nodes() {
        let s: Sig = Signals::new();
        let cx = &mut ();
        let outer = s.cell(1);
        let inner_cell = s.cell(2);
        let sum = sum_of(&s, cx, span(), vec![outer, inner_cell], 0);
        assert_eq!(s.live_count(), 3);
        s.release(&[inner_cell, sum]);
        assert_eq!(s.live_count(), 1);
        assert!(!s.is_live(sum));
        assert!(s.is_live(outer));
    }

    #[test]
    fn a_released_cell_keeps_its_last_value_and_ignores_writes() {
        let s: Sig = Signals::new();
        let cx = &mut ();
        let cell = s.cell(5);
        s.release(&[cell]);
        assert!(!s.is_live(cell));
        assert_eq!(s.live_count(), 0);
        s.write(cell, 9);
        assert_eq!(s.read(cx, cell), Ok(5));
        assert_eq!(s.peek(cell), Ok(5));
        assert!(s.flush(cx).is_empty());
        assert_eq!(s.live_count(), 0);
    }

    #[test]
    fn a_released_memo_keeps_its_last_value_and_does_not_run_again() {
        let s: Sig = Signals::new();
        let cx = &mut ();
        let cell = s.cell(5);
        let twice = s.memo(cx, span(), None, move |sig, cx| Ok(sig.read(cx, cell)? * 2));
        let reader = s.memo(cx, span(), None, move |sig, cx| sig.read(cx, twice));
        s.release(&[twice]);
        assert!(!s.is_live(twice));
        s.write(cell, 9);
        assert!(s.flush(cx).is_empty());
        assert_eq!(s.read(cx, twice), Ok(10));
        assert_eq!(s.read(cx, reader), Ok(10));
        s.release(&[twice, reader, cell]);
        assert_eq!(s.live_count(), 0);
    }

    #[test]
    fn dependencies_follow_the_branch_taken() {
        let s: Sig = Signals::new();
        let cx = &mut ();
        let flag = s.cell(1);
        let x = s.cell(10);
        let y = s.cell(20);
        let picked = s.memo(
            cx,
            span(),
            None,
            move |sig, cx| {
                if sig.read(cx, flag)? != 0 {
                    sig.read(cx, x)
                } else {
                    sig.read(cx, y)
                }
            },
        );
        assert_eq!(s.deps(picked), vec![flag, x]);
        s.write(flag, 0);
        s.flush(cx);
        assert_eq!(s.deps(picked), vec![flag, y]);
    }

    #[test]
    fn mark_all_runs_every_memo_again_and_keeps_the_cells() {
        let s: Sig = Signals::new();
        let cx = &mut ();
        let a = s.cell(1);
        let runs = Rc::new(Cell::new(0));
        let counted = runs.clone();
        let doubled = s.memo(cx, span(), None, move |sig, cx| {
            counted.set(counted.get() + 1);
            Ok(sig.read(cx, a)? * 2)
        });
        assert_eq!(s.peek(doubled), Ok(2));
        runs.set(0);

        s.mark_all();
        assert_eq!(s.flush(cx), Vec::new(), "no binding changed: its value is the same");
        assert_eq!(runs.get(), 1, "the memo runs once again, though nothing it reads changed");
        assert_eq!(s.peek(doubled), Ok(2));
        assert_eq!(s.peek(a), Ok(1), "the cell keeps its value");
    }

    #[test]
    fn a_write_inside_a_computation_is_forbidden_with_both_locations() {
        let s: Sig = Signals::new();
        let cx = &mut ();
        let loc = Span { start: kachel_diag::Pos { line: 3, col: 5 }, end: kachel_diag::Pos { line: 3, col: 9 } };
        let seen: Rc<RefCell<Option<Forbidden>>> = Rc::new(RefCell::new(None));
        let sink = seen.clone();
        let _m = s.memo(cx, loc, None, move |_sig, _cx| {
            let r = forbid_in_computation("state a", span());
            *sink.borrow_mut() = r.err();
            Ok(0)
        });
        let got = seen.borrow().clone().expect("forbidden inside the computation");
        assert_eq!(got.what, "state a");
        assert_eq!(got.origin, loc);
        assert!(forbid_in_computation("state a", span()).is_ok(), "outside a computation a write is allowed");
    }
}
