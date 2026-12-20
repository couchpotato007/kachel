//! Instance keys (ADR 0044, Part B): a stable 64-bit key per instance of a mono program. Two instances have the same key
//! when their code is the same, that is, when their functions are equal and so are the keys of everything they call. The
//! cache (`JitCache`) maps keys to compiled code.
//!
//! Mutually recursive instances form a strongly connected component (SCC): their key is computed from all members
//! together, and each member's key is that key with its position in the component, so a member's code cannot be
//! mistaken for another's.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use kachel_ir::{referenced_instances, relabel_instances, MonoProgram};

/// The word of a closure object that names its instance (`ClosureSite::function`): the instance's key, below the built-in
/// base of the interpreter's function words (`kachel-ir`'s `words.rs`). It is the same in every compilation that has the
/// instance, while an index of the instance or of the program's functions would change when the program changes.
pub(crate) fn closure_word(key: u64) -> u64 {
    key & ((1 << 40) - 1)
}

/// The key of each instance of `mono`, by instance index. A body is hashed with each instance it refers to replaced by
/// that instance's key, so no index of `mono` is in a key: a program with new instances keeps the keys of the others.
/// Members of a strongly connected component refer to each other by their position in the component, in a canonical
/// order (by function name, then type arguments).
pub(crate) fn instance_keys(mono: &MonoProgram) -> Vec<u64> {
    let n = mono.instances.len();
    let edges: Vec<Vec<usize>> = mono
        .instances
        .iter()
        .map(|instance| referenced_instances(&instance.func.body))
        .collect();
    let mut keys = vec![0u64; n];
    // Tarjan emits a component after every component it reaches, so the callees' keys are known when a component is hashed.
    for component in strongly_connected_components(&edges) {
        let mut order = component.clone();
        order.sort_by_cached_key(|&m| (mono.instances[m].func.name.clone(), format!("{:?}", mono.instances[m].type_args)));
        let mut rank = vec![usize::MAX; n];
        for (position, &m) in order.iter().enumerate() {
            rank[m] = position;
        }
        // The text of each member: its type arguments and its function, with the instance references replaced.
        let texts: Vec<String> = order
            .iter()
            .map(|&m| {
                let instance = &mono.instances[m];
                let label = |w: usize| if rank[w] != usize::MAX { usize::MAX - rank[w] } else { keys[w] as usize };
                let mut func = instance.func.clone();
                func.body = relabel_instances(&instance.func.body, &label);
                format!("{:?}|{:?}", instance.type_args, func)
            })
            .collect();
        let mut hasher = DefaultHasher::new();
        texts.hash(&mut hasher);
        let component_key = hasher.finish();
        for (position, &m) in order.iter().enumerate() {
            let mut member = DefaultHasher::new();
            component_key.hash(&mut member);
            position.hash(&mut member);
            keys[m] = member.finish();
        }
    }
    keys
}

/// The strongly connected components of the graph `edges`, each sorted, the callees' components before their callers'.
pub(crate) fn strongly_connected_components(edges: &[Vec<usize>]) -> Vec<Vec<usize>> {
    struct Tarjan<'a> {
        edges: &'a [Vec<usize>],
        index: Vec<Option<usize>>,
        low: Vec<usize>,
        on_stack: Vec<bool>,
        stack: Vec<usize>,
        next: usize,
        out: Vec<Vec<usize>>,
    }
    impl Tarjan<'_> {
        fn visit(&mut self, v: usize) {
            self.index[v] = Some(self.next);
            self.low[v] = self.next;
            self.next += 1;
            self.stack.push(v);
            self.on_stack[v] = true;
            for &w in &self.edges[v] {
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
                let mut component = Vec::new();
                while let Some(w) = self.stack.pop() {
                    self.on_stack[w] = false;
                    component.push(w);
                    if w == v {
                        break;
                    }
                }
                component.sort_unstable();
                self.out.push(component);
            }
        }
    }
    let n = edges.len();
    let mut tarjan = Tarjan {
        edges,
        index: vec![None; n],
        low: vec![0; n],
        on_stack: vec![false; n],
        stack: Vec::new(),
        next: 0,
        out: Vec::new(),
    };
    for v in 0..n {
        if tarjan.index[v].is_none() {
            tarjan.visit(v);
        }
    }
    tarjan.out
}
