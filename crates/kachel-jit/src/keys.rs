//! Instance keys (ADR 0044, Part B): a stable 64-bit key per instance of a mono program. Two instances have the same key
//! when their code is the same, that is, when their functions are equal and so are the keys of everything they call. The
//! cache (`JitCache`) maps keys to compiled code.
//!
//! Mutually recursive instances form a strongly connected component (SCC): their key is computed from all members
//! together, and each member's key is that key with its position in the component, so a member's code cannot be
//! mistaken for another's.

use std::collections::hash_map::DefaultHasher;
use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};

use kachel_ir::{referenced_instances, MonoProgram};

/// The key of each instance of `mono`, by instance index.
pub(crate) fn instance_keys(mono: &MonoProgram) -> Vec<u64> {
    let edges: Vec<Vec<usize>> = mono
        .instances
        .iter()
        .map(|instance| referenced_instances(&instance.func.body))
        .collect();
    let mut keys = vec![0u64; mono.instances.len()];
    // Tarjan emits a component after every component it reaches, so the callees' keys are known when a component is hashed.
    for component in strongly_connected_components(&edges) {
        let mut in_component = vec![false; mono.instances.len()];
        for &m in &component {
            in_component[m] = true;
        }
        let mut hasher = DefaultHasher::new();
        for &m in &component {
            let instance = &mono.instances[m];
            format!("{:?}", instance.func).hash(&mut hasher);
            format!("{:?}", instance.type_args).hash(&mut hasher);
        }
        let outside: BTreeSet<usize> = component
            .iter()
            .flat_map(|&m| edges[m].iter().copied())
            .filter(|&w| !in_component[w])
            .collect();
        for w in outside {
            keys[w].hash(&mut hasher);
        }
        let component_key = hasher.finish();
        for (position, &m) in component.iter().enumerate() {
            let mut member = DefaultHasher::new();
            component_key.hash(&mut member);
            position.hash(&mut member);
            keys[m] = member.finish();
        }
    }
    keys
}

/// The strongly connected components of the graph `edges`, each sorted, the callees' components before their callers'.
fn strongly_connected_components(edges: &[Vec<usize>]) -> Vec<Vec<usize>> {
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
