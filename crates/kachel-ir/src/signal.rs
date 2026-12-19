//! The signal runtime (SPEC 10.2, ADR 0009): cells, memos and bindings with runtime dependency tracking.
//!
//! The runtime is independent of the interpreter: values are generic, and a computation is a closure that reads other
//! nodes through the runtime handle. A cell holds a value written by a handler. A memo is recomputed when something it
//! read changed, and its dependents only when its value really changed (its `eq` says so). A binding is a memo whose
//! changes `flush` reports, so that the interpreter can update the node that owns the property.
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

/// A handle to a runtime. Cloning it shares the runtime.
pub struct Signals<V> {
    inner: Rc<RefCell<Store<V>>>,
}

impl<V> Clone for Signals<V> {
    fn clone(&self) -> Self {
        Signals {
            inner: Rc::clone(&self.inner),
        }
    }
}

/// The state of a computed node: clean, maybe changed (a dependency may have changed), or dirty (a dependency did).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum State {
    Clean,
    Check,
    Dirty,
}

type ComputeFn<V> = Rc<dyn Fn(&Signals<V>) -> V>;

enum Kind<V> {
    Cell,
    Computed {
        compute: ComputeFn<V>,
        eq: Option<EqFn<V>>,
        binding: bool,
        origin: Span,
    },
}

struct Node<V> {
    /// `None` only while a computed node runs for the first time.
    value: Option<V>,
    /// Bumped whenever the value changes, so that dependents can tell whether to run again.
    version: u64,
    state: State,
    /// One more than the highest height of the dependencies (cells are 0).
    height: u32,
    /// The dependencies read by the last run, with the version each had then.
    deps: Vec<(NodeId, u64)>,
    dependents: Vec<NodeId>,
    kind: Kind<V>,
}

struct Slot<V> {
    generation: u32,
    node: Option<Node<V>>,
}

/// The node table of a runtime.
struct Store<V> {
    slots: Vec<Slot<V>>,
    free: Vec<u32>,
    /// The nodes that may have to be refreshed by `flush`.
    queue: Vec<NodeId>,
    /// Identifies this runtime in the tracking stack.
    rt: usize,
}

impl<V> Store<V> {
    fn node(&self, id: NodeId) -> Option<&Node<V>> {
        let slot = self.slots.get(id.index as usize)?;
        if slot.generation != id.generation {
            return None;
        }
        slot.node.as_ref()
    }

    fn node_mut(&mut self, id: NodeId) -> Option<&mut Node<V>> {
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
fn raise<V>(st: &mut Store<V>, id: NodeId) {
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

/// Marks `id` as `s` (at least) and, when it was clean, its dependents as `Check`, and queues it.
fn mark<V>(st: &mut Store<V>, id: NodeId, s: State) {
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

impl<V: Clone + 'static> Signals<V> {
    /// A new, empty runtime.
    pub fn new() -> Self {
        let rt = NEXT_RUNTIME.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Signals {
            inner: Rc::new(RefCell::new(Store {
                slots: Vec::new(),
                free: Vec::new(),
                queue: Vec::new(),
                rt,
            })),
        }
    }

    fn rt_id(&self) -> usize {
        self.inner.borrow().rt
    }

    fn alloc(&self, kind: Kind<V>, value: Option<V>, state: State) -> NodeId {
        let mut st = self.inner.borrow_mut();
        let node = Node {
            value,
            version: 0,
            state,
            height: 0,
            deps: Vec::new(),
            dependents: Vec::new(),
            kind,
        };
        if let Some(index) = st.free.pop() {
            let slot = &mut st.slots[index as usize];
            slot.node = Some(node);
            NodeId {
                index,
                generation: slot.generation,
            }
        } else {
            let index = st.slots.len() as u32;
            st.slots.push(Slot {
                generation: 0,
                node: Some(node),
            });
            NodeId { index, generation: 0 }
        }
    }

    /// A cell holding `value`. Only `write` changes it.
    pub fn cell(&self, value: V) -> NodeId {
        self.alloc(Kind::Cell, Some(value), State::Clean)
    }

    /// A memo: computed now, and again when something it read changed. `eq` cuts propagation off when the new value
    /// equals the old one.
    pub fn memo(
        &self,
        origin: Span,
        eq: Option<EqFn<V>>,
        compute: impl Fn(&Signals<V>) -> V + 'static,
    ) -> NodeId {
        self.computed(origin, eq, compute, false)
    }

    /// A binding: like a memo, but `flush` reports the bindings whose value changed.
    pub fn binding(
        &self,
        origin: Span,
        eq: Option<EqFn<V>>,
        compute: impl Fn(&Signals<V>) -> V + 'static,
    ) -> NodeId {
        self.computed(origin, eq, compute, true)
    }

    fn computed(
        &self,
        origin: Span,
        eq: Option<EqFn<V>>,
        compute: impl Fn(&Signals<V>) -> V + 'static,
        binding: bool,
    ) -> NodeId {
        let compute: ComputeFn<V> = Rc::new(compute);
        let id = self.alloc(
            Kind::Computed {
                compute,
                eq,
                binding,
                origin,
            },
            None,
            State::Dirty,
        );
        self.rerun(id);
        id
    }

    fn version(&self, id: NodeId) -> u64 {
        self.inner.borrow().node(id).map_or(0, |n| n.version)
    }

    fn is_binding(&self, id: NodeId) -> bool {
        matches!(
            self.inner.borrow().node(id).map(|n| &n.kind),
            Some(Kind::Computed { binding: true, .. })
        )
    }

    /// Brings a computed node up to date: runs it if a dependency changed, and otherwise makes it clean.
    fn refresh(&self, id: NodeId) {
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
                self.refresh(dep);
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
        self.rerun(id);
    }

    /// Runs a computed node with dependency tracking, relinks its dependencies and stores the value. Returns whether
    /// the value changed.
    fn rerun(&self, id: NodeId) -> bool {
        let (compute, eq, origin) = {
            let mut st = self.inner.borrow_mut();
            let Some(n) = st.node_mut(id) else {
                return false;
            };
            n.state = State::Clean;
            match &n.kind {
                Kind::Computed {
                    compute, eq, origin, ..
                } => (compute.clone(), eq.clone(), *origin),
                Kind::Cell => unreachable!("cells are not computed"),
            }
        };
        let rt = self.rt_id();
        FRAMES.with(|f| f.borrow_mut().push(Frame { rt, origin, deps: Vec::new() }));
        let new = compute(self);
        let frame = FRAMES
            .with(|f| f.borrow_mut().pop())
            .expect("the frame pushed for this run");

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
        let changed = match (&n.value, &eq) {
            (Some(old), Some(same)) => !same(old, &new),
            _ => true,
        };
        if changed {
            n.value = Some(new);
            n.version += 1;
        }
        raise(&mut st, id);
        changed
    }

    fn track(&self, id: NodeId, version: u64) {
        let rt = self.rt_id();
        FRAMES.with(|f| {
            if let Some(top) = f.borrow_mut().last_mut() {
                if top.rt == rt && !top.deps.iter().any(|(d, _)| *d == id) {
                    top.deps.push((id, version));
                }
            }
        });
    }

    /// The value of a node. Inside a computation the node becomes a dependency. A stale computed node is brought up
    /// to date first, so a read after a write sees the new derived values.
    pub fn read(&self, id: NodeId) -> V {
        self.refresh(id);
        let (value, version) = {
            let st = self.inner.borrow();
            let n = st.node(id).expect("read of a live node");
            (n.value.clone().expect("a computed node has a value"), n.version)
        };
        self.track(id, version);
        value
    }

    /// The value of a node, as `read` does, but without becoming a dependency.
    pub fn read_untracked(&self, id: NodeId) -> V {
        self.refresh(id);
        self.peek(id)
    }

    /// The value currently stored for a node, without refreshing it.
    pub fn peek(&self, id: NodeId) -> V {
        let st = self.inner.borrow();
        st.node(id)
            .and_then(|n| n.value.clone())
            .expect("peek of a live node with a value")
    }

    /// Stores a new value in a cell. Its dependents are marked stale; they run at the next `flush`.
    pub fn write(&self, id: NodeId, value: V) {
        let mut st = self.inner.borrow_mut();
        let dependents = {
            let n = st.node_mut(id).expect("write to a live cell");
            assert!(matches!(n.kind, Kind::Cell), "only cells are written");
            n.value = Some(value);
            n.version += 1;
            n.dependents.clone()
        };
        for d in dependents {
            mark(&mut st, d, State::Check);
        }
    }

    /// Refreshes the stale computed nodes, the lowest first, each at most once. Returns the bindings whose value
    /// changed, in the order they ran.
    pub fn flush(&self) -> Vec<NodeId> {
        let mut changed = Vec::new();
        loop {
            let next = {
                let mut st = self.inner.borrow_mut();
                let queue = std::mem::take(&mut st.queue);
                let mut stale: Vec<NodeId> = queue
                    .into_iter()
                    .filter(|id| st.node(*id).is_some_and(|n| n.state != State::Clean))
                    .collect();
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
            self.refresh(id);
            if self.is_binding(id) && self.version(id) != before {
                changed.push(id);
            }
        }
        changed
    }

    /// Destroys nodes, e.g. the nodes of a scope that is gone. A released id is no longer live.
    pub fn release(&self, ids: &[NodeId]) {
        let mut st = self.inner.borrow_mut();
        for &id in ids {
            let node = {
                let Some(slot) = st.slots.get_mut(id.index as usize) else {
                    continue;
                };
                if slot.generation != id.generation {
                    continue;
                }
                let Some(node) = slot.node.take() else {
                    continue;
                };
                slot.generation += 1;
                node
            };
            st.free.push(id.index);
            for (dep, _) in node.deps {
                if let Some(d) = st.node_mut(dep) {
                    d.dependents.retain(|x| *x != id);
                }
            }
            for d in node.dependents {
                if let Some(n) = st.node_mut(d) {
                    n.deps.retain(|(x, _)| *x != id);
                }
            }
        }
    }

    /// The number of live nodes.
    pub fn live_count(&self) -> usize {
        self.inner.borrow().slots.iter().filter(|s| s.node.is_some()).count()
    }

    /// Whether a node is still alive.
    pub fn is_live(&self, id: NodeId) -> bool {
        self.inner.borrow().node(id).is_some()
    }

    /// The dependencies a computed node read on its last run, in the order it read them.
    pub fn deps(&self, id: NodeId) -> Vec<NodeId> {
        self.inner
            .borrow()
            .node(id)
            .map(|n| n.deps.iter().map(|(d, _)| *d).collect())
            .unwrap_or_default()
    }
}

/// Whether a write of `what` at `write` is allowed here: not inside a binding or `derived` computation (E0510).
pub fn forbid_in_computation(what: &str, write: Span) -> Result<(), Forbidden> {
    FRAMES.with(|f| match f.borrow().last() {
        None => Ok(()),
        Some(top) => Err(Forbidden {
            what: what.to_string(),
            write,
            origin: top.origin,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn span() -> Span {
        let at = kachel_diag::Pos { line: 1, col: 1 };
        Span { start: at, end: at }
    }

    #[test]
    fn diamond_runs_each_node_once_and_in_topological_order() {
        let s: Signals<i64> = Signals::new();
        let a = s.cell(1);
        let log: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
        let (lb, lc, ld) = (log.clone(), log.clone(), log.clone());
        let b = s.memo(span(), None, move |sig| {
            lb.borrow_mut().push("b");
            sig.read(a) + 1
        });
        let c = s.memo(span(), None, move |sig| {
            lc.borrow_mut().push("c");
            sig.read(a) * 2
        });
        let runs_d = Rc::new(Cell::new(0));
        let rd = runs_d.clone();
        let d = s.memo(span(), None, move |sig| {
            rd.set(rd.get() + 1);
            ld.borrow_mut().push("d");
            sig.read(b) + sig.read(c)
        });
        assert_eq!(s.peek(d), 2 + 2);
        log.borrow_mut().clear();
        runs_d.set(0);

        s.write(a, 5);
        s.flush();

        assert_eq!(runs_d.get(), 1, "d runs exactly once per batch");
        assert_eq!(s.peek(d), 6 + 10);
        let log = log.borrow();
        let pos = |name| log.iter().position(|n| *n == name).expect("ran");
        assert!(pos("b") < pos("d") && pos("c") < pos("d"), "d runs after b and c: {log:?}");
        assert_eq!(log.iter().filter(|n| **n == "b").count(), 1);
        assert_eq!(log.iter().filter(|n| **n == "c").count(), 1);
    }

    #[test]
    fn a_write_is_visible_to_reads_before_flush() {
        let s: Signals<i64> = Signals::new();
        let a = s.cell(1);
        let twice = s.memo(span(), None, move |sig| sig.read(a) * 2);
        s.write(a, 7);
        assert_eq!(s.peek(a), 7);
        assert_eq!(s.read_untracked(twice), 14, "a derived read before flush is up to date");
    }

    #[test]
    fn an_equal_memo_value_does_not_propagate() {
        let s: Signals<i64> = Signals::new();
        let a = s.cell(1);
        let parity = s.memo(span(), Some(Rc::new(|x: &i64, y: &i64| x == y)), move |sig| sig.read(a) % 2);
        let runs = Rc::new(Cell::new(0));
        let r = runs.clone();
        let _b = s.binding(span(), None, move |sig| {
            r.set(r.get() + 1);
            sig.read(parity)
        });
        assert_eq!(runs.get(), 1);
        s.write(a, 3);
        let changed = s.flush();
        assert!(changed.is_empty(), "parity did not change, so the binding did not run again");
        assert_eq!(runs.get(), 1);
    }

    #[test]
    fn a_memo_without_eq_always_propagates() {
        let s: Signals<i64> = Signals::new();
        let a = s.cell(1);
        let runs = Rc::new(Cell::new(0));
        let r = runs.clone();
        let _b = s.binding(span(), None, move |sig| {
            r.set(r.get() + 1);
            sig.read(a)
        });
        s.write(a, 1);
        s.flush();
        assert_eq!(runs.get(), 2, "a write of an equal value still runs the binding without eq");
    }

    #[test]
    fn flush_reports_the_bindings_whose_value_changed() {
        let s: Signals<i64> = Signals::new();
        let a = s.cell(1);
        let b = s.binding(span(), None, move |sig| sig.read(a) + 10);
        let _c = s.binding(span(), Some(Rc::new(|x: &i64, y: &i64| x == y)), move |sig| sig.read(a) / 10);
        s.write(a, 2);
        assert_eq!(s.flush(), vec![b]);
        assert_eq!(s.peek(b), 12);
    }

    #[test]
    fn releasing_a_scope_drops_its_nodes() {
        let s: Signals<i64> = Signals::new();
        let outer = s.cell(1);
        let inner_cell = s.cell(2);
        let sum = s.memo(span(), None, move |sig| sig.read(outer) + sig.read(inner_cell));
        assert_eq!(s.live_count(), 3);
        s.release(&[inner_cell, sum]);
        assert_eq!(s.live_count(), 1);
        assert!(!s.is_live(sum));
        assert!(s.is_live(outer));
    }

    #[test]
    fn dependencies_follow_the_branch_taken() {
        let s: Signals<i64> = Signals::new();
        let flag = s.cell(1);
        let x = s.cell(10);
        let y = s.cell(20);
        let picked = s.memo(span(), None, move |sig| if sig.read(flag) != 0 { sig.read(x) } else { sig.read(y) });
        assert_eq!(s.deps(picked), vec![flag, x]);
        s.write(flag, 0);
        s.flush();
        assert_eq!(s.deps(picked), vec![flag, y]);
    }

    #[test]
    fn a_write_inside_a_computation_is_forbidden_with_both_locations() {
        let s: Signals<i64> = Signals::new();
        let a = s.cell(1);
        let loc = Span { start: kachel_diag::Pos { line: 3, col: 5 }, end: kachel_diag::Pos { line: 3, col: 9 } };
        let seen: Rc<RefCell<Option<Forbidden>>> = Rc::new(RefCell::new(None));
        let sink = seen.clone();
        let _m = s.memo(loc, None, move |_sig| {
            let r = forbid_in_computation("state a", span());
            *sink.borrow_mut() = r.err();
            0
        });
        let got = seen.borrow().clone().expect("forbidden inside the computation");
        assert_eq!(got.what, "state a");
        assert_eq!(got.origin, loc);
        assert!(forbid_in_computation("state a", span()).is_ok(), "outside a computation a write is allowed");
        let _ = a;
    }
}
