//! What a surface knows of the program for its nodes (ADR 0078): the props as program values, the signals they read and the scope of a
//! component, by node identity. The scene, `find` and the handlers read it. The render tree holds none of it.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use kachel_ir::{Owned, Ty};

use crate::Scope;

/// The program's side of one node.
#[derive(Debug, Clone)]
pub struct Fact {
    /// The props of the element, by label, as program values.
    pub props: Vec<(Rc<str>, Owned)>,
    /// For each bound prop, the names of the signals it reads now (the bindings of the scene, ADR 0024).
    pub deps: Vec<(Rc<str>, Vec<String>)>,
    /// The scope of a component node, `None` for every other node.
    pub scope: Option<Scope>,
    /// The pictures of the `Image` paints in the props, by path, as the loader gave them (#175): the scene shows them.
    pub images: Vec<(String, kachel_image::State)>,
}

/// The facts of the nodes of a surface and of its popups and panels, by identity.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    /// Each with the number of the commit that brought it (`merge`).
    nodes: HashMap<Arc<str>, (u64, Fact)>,
}

impl Facts {
    /// The fact of the node with the identity `ident`, if the node has one.
    pub fn get(&self, ident: &str) -> Option<&Fact> {
        self.nodes.get(ident).map(|(_, fact)| fact)
    }

    /// Stores the fact of the node with the identity `ident`, replacing the one it had.
    pub fn insert(&mut self, ident: Arc<str>, fact: Fact) {
        self.nodes.insert(ident, (0, fact));
    }

    /// The value of the prop `label` of the node `ident`.
    pub fn prop(&self, ident: &str, label: &str) -> Option<&Owned> {
        self.get(ident).and_then(|fact| crate::prop(&fact.props, label))
    }

    /// The prop `label` of the node `ident`, cloned, when it is a function: the handlers of the node (`on_click` and the
    /// others) are read this way. Any other prop gives `None`.
    pub fn handler(&self, ident: &str, label: &str) -> Option<Owned> {
        self.prop(ident, label).filter(|value| matches!(value.info().ty(), Ty::Fn(..))).cloned()
    }

    /// Takes the facts of `new`, which come with the commit `commit`: each of its identities gets its new fact, and the other facts stay, as a node that is
    /// leaving keeps its last ones.
    pub fn merge(&mut self, new: Facts, commit: u64) {
        self.nodes.extend(new.nodes.into_iter().map(|(ident, (_, fact))| (ident, (commit, fact))));
    }

    /// The pictures that the nodes show, by path and state, in no order (the tests of the loader read them).
    #[cfg(test)]
    pub(crate) fn pictures(&self) -> Vec<(String, kachel_image::State)> {
        self.nodes.values().flat_map(|(_, fact)| fact.images.clone()).collect()
    }

    /// Keeps only the facts whose identity `keep` accepts.
    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.nodes.retain(|ident, _| keep(ident));
    }

    /// Drops the facts of the nodes `idents`, which were gone after the commit `commit`. A node that a later commit brought
    /// back keeps its fact.
    pub fn remove(&mut self, idents: &[Arc<str>], commit: u64) {
        for ident in idents {
            if self.nodes.get(ident).is_some_and(|(since, _)| *since <= commit) {
                self.nodes.remove(ident);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kachel_rt::typeinfo::type_info;

    /// A `float` value.
    fn float(value: f64) -> Owned {
        Owned::new(vec![value.to_bits()], type_info(&Ty::Float))
    }

    /// A function value: a closure with no environment, which no test calls.
    fn function() -> Owned {
        let ty = Ty::Fn(Vec::new(), Box::new(Ty::Unit));
        Owned::new(vec![kachel_rt::closure_new(0, Vec::new(), &[])], type_info(&ty))
    }

    /// The fact of a node with the props `props` and no signals or scope.
    fn fact(props: Vec<(&str, Owned)>) -> Fact {
        Fact {
            props: props.into_iter().map(|(label, value)| (Rc::from(label), value)).collect(),
            deps: Vec::new(),
            scope: None,
            images: Vec::new(),
        }
    }

    #[test]
    fn merge_replaces_and_keeps_the_others() {
        let mut facts = Facts::default();
        facts.insert(Arc::from("0"), fact(vec![("width", float(10.0))]));
        facts.insert(Arc::from("0/1"), fact(vec![("width", float(20.0))]));
        let mut new = Facts::default();
        new.insert(Arc::from("0"), fact(vec![("width", float(30.0))]));
        facts.merge(new, 1);
        assert_eq!(facts.prop("0", "width").map(|value| value.words()[0]), Some(30.0f64.to_bits()));
        assert_eq!(facts.prop("0/1", "width").map(|value| value.words()[0]), Some(20.0f64.to_bits()));
    }

    #[test]
    fn a_node_that_came_back_in_a_later_commit_keeps_its_fact() {
        let mut facts = Facts::default();
        for (ident, commit) in [("0/1", 1), ("0/2", 3)] {
            let mut new = Facts::default();
            new.insert(Arc::from(ident), fact(vec![("width", float(1.0))]));
            facts.merge(new, commit);
        }
        facts.remove(&[Arc::from("0/1"), Arc::from("0/2")], 2);
        assert!(facts.get("0/1").is_none(), "the node was gone after commit 2");
        assert!(facts.get("0/2").is_some(), "commit 3 brought the node back");
    }

    #[test]
    fn a_handler_is_a_function_prop() {
        let mut facts = Facts::default();
        facts.insert(Arc::from("0"), fact(vec![("on_click", function()), ("width", float(1.0))]));
        assert!(facts.handler("0", "on_click").is_some());
        assert!(facts.handler("0", "width").is_none(), "a number is not a handler");
        assert!(facts.handler("0", "on_key").is_none(), "a missing prop is not a handler");
        assert!(facts.handler("9", "on_click").is_none(), "a node without a fact has no handler");
    }
}
