//! The reactive instance tree of a shell (SPEC 10.1, 10.2, ADR 0022 to ADR 0024). A component body runs once, when its
//! instance is built. Its element props are bindings of the runtime: the tree keeps the binding of each prop and reads it
//! when the tree is shown. A changed binding touches only its owner: a prop of a child instance (written into the child's
//! cell), or a region (`if`, `match` or `for`) that is rebuilt, reconciled by key. A component that panics is replaced by
//! an error node (ADR 0023); that is the owner of the binding that panicked.

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use kachel_diag::Span;
use kachel_ir::{
    element_or_region, owned_int, owned_record, owned_signal, owned_unit, signal_of, Component, ElementKind,
    ElementOrRegion, ElementValue, JsonSchema, NodeId, Owned, Panic, Program, Region, Runtime, Session,
};

use crate::facts::{Fact, Facts};
use crate::look::Look;
use crate::paint::Assets;
use crate::{builtin_kind, element_handlers, handlers_of, id_of, Handlers, Kind, Node, NodeData, Scope as NodeScope};

/// An index of the arena of entries.
type Idx = usize;

/// The values of named signals (`state` or `derived`), by name.
use crate::reload::CarriedState;

pub(crate) type NamedValues = Vec<(Arc<str>, Owned)>;

/// Where the value of a binding goes when it changes (see `Tree::settle`).
#[derive(Debug, Clone, Copy)]
enum Target {
    /// An element prop: read when the tree is shown; a failure replaces the scope that owns the element. The element is
    /// the entry at the index.
    Prop(Idx),
    /// The prop of the child instance `scope`: its cell is written with the value of the binding.
    Sink { cell: NodeId, scope: usize },
    /// The selector of a region (`if` or `match`).
    Select(Idx),
    /// The items of a `for` region.
    Items(Idx),
}

/// The scope that owns a binding, and where its changes go.
#[derive(Debug, Clone, Copy)]
struct Owner {
    scope: usize,
    target: Target,
}

/// Where the value of a prop of a component instance comes from.
enum Source {
    /// The binding of the element that sets the prop, owned by the scope of that element.
    Binding { id: NodeId, owner: usize },
    /// A plain value: the props given to the root (`--props`).
    Given(Owned),
}

/// A `state` or `derived` declaration of a body: its name, its signal, whether it is derived, the schema of a state, and
/// the type of a state as the checker prints it (ADR 0034).
type Declaration = (Arc<str>, NodeId, bool, Option<JsonSchema>, Option<String>);

/// One component instance: its props and declarations, the signals it owns, and the root of its tree.
struct ScopeData {
    component: String,
    /// The `for` item this instance was built for: its key, shown in the path as `[key]`.
    keyed: Option<String>,
    alive: bool,
    /// The element the instance returned, or its error node.
    root: Idx,
    /// The cells of the props, by label.
    props: Vec<(Arc<str>, NodeId)>,
    /// The `state` and `derived` declarations of the body.
    declared: Vec<Declaration>,
    /// The signals the instance owns (its cells and memos, and those of its props): released with it.
    owned: Vec<NodeId>,
    /// The surface this scope belongs to: the index of the surface's own scope, or `usize::MAX` outside shells (ADR 0030).
    surface: usize,
    /// The data of the instance's node changed (a prop was written) and was not handed over since (see `Handed`).
    fresh: Cell<bool>,
}

/// The `state` and `derived` values of a package (ADR 0090): they are made before the tree and live as long as the program.
struct PackageScope {
    /// The path of the package, `main` for the root package: its place in the inspector and in `--state`.
    path: String,
    declared: Vec<Declaration>,
}

/// One item of a `for` region, or the branch of an `if` or `match` (its key is then the index): its children, and the
/// signals made for it.
struct Group {
    key: Owned,
    item: Owned,
    /// The cell that holds the item, when the body reads the item as a signal (ADR 0028).
    cell: Option<NodeId>,
    children: Vec<Idx>,
    owned: Vec<NodeId>,
}

enum Entry {
    /// A free slot of the arena.
    Free,
    /// A built-in element: its props (their bindings) and its children. `fresh` is set when its data changed and was not
    /// handed over since (see `Handed`).
    Element { kind: ElementKind, props: Vec<(Arc<str>, NodeId)>, children: Vec<Idx>, fresh: Cell<bool> },
    /// A component instance; its tree is in its scope.
    Instance { scope: usize },
    /// A control-flow region: its groups, and its selector or items binding.
    Region { scope: usize, region: Rc<Region>, groups: Vec<Group>, ids: Vec<NodeId> },
    /// A component that panicked: its error node (ADR 0023). `fresh` as for an element.
    Error { component: String, code: &'static str, message: String, at: String, fresh: Cell<bool> },
}

/// The pictures of an element with an `on_load`, and whether they can be shown.
type Told = (Vec<kachel_image::Key>, Result<(), String>);

/// The birth of a node (ADR 0078): the place of its entry in the arena, and a number that no other entry has or had. An identity
/// is used again when an element comes back; its birth is not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Birth {
    slot: Idx,
    number: u64,
}

/// What the program hands to the render tree (ADR 0078): the shape of the tree, and the data of the nodes that changed. A
/// node without data has the data of the frame before.
pub struct Handed {
    pub(crate) ident: Arc<str>,
    pub(crate) birth: Birth,
    pub(crate) data: Option<Arc<NodeData>>,
    pub(crate) children: Vec<Handed>,
}

/// The name of a picture in a warning: the image at its path as written, or a picture of pixels (whose path is none).
fn picture_name(key: &kachel_image::Key) -> String {
    match key {
        kachel_image::Key::Path(path) => format!("the image `{path}`"),
        kachel_image::Key::Pixels(_) => "a picture from pixels".to_string(),
    }
}

impl Handed {
    /// The node of this tree, with its data. Every node must have data here, as a snapshot hands over all of them.
    pub(crate) fn into_node(self) -> Node {
        let data = self.data.unwrap_or_else(|| unreachable!("a snapshot has the data of every node"));
        Node::new(self.ident, data, self.children.into_iter().map(Handed::into_node).collect()).born(self.birth)
    }

    /// Adds the identities of the nodes that come with their data to `out`: every new node is among them.
    pub(crate) fn changed(&self, out: &mut HashSet<Arc<str>>) {
        if self.data.is_some() {
            out.insert(Arc::clone(&self.ident));
        }
        for child in &self.children {
            child.changed(out);
        }
    }
}

/// A `--state` value that cannot be set: the code of the driver diagnostic and its message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateError {
    pub code: &'static str,
    pub message: String,
}

/// The reactive tree of one shell. It owns the arena and the scopes, and works through a session of the interpreter.
pub struct Tree<'s, 'a> {
    runtime: &'s mut Runtime<'a>,
    program: &'a Program,
    /// The shaders and pictures of the program, read by the paints of the nodes (#175).
    assets: Assets,
    entries: Vec<Entry>,
    /// The number of the birth of each entry, 0 for a free one.
    births: Vec<u64>,
    /// The births so far.
    born: u64,
    free: Vec<Idx>,
    scopes: Vec<ScopeData>,
    packages: Vec<PackageScope>,
    owners: HashMap<NodeId, Owner>,
    /// The elements that use a prop signal, in the order they were built, with their scope. An element value can be built
    /// by two branches of an `if` (a body passed through a component in both of them), so its signals are released only
    /// when the last of these elements goes (#412).
    users: HashMap<NodeId, Vec<(Idx, usize)>>,
    /// The key of the `for` item being built, if any: the instances built for it are keyed by it.
    key_context: Option<String>,
    root: Idx,
    /// The panics that replaced a component by an error node, in the order they happened.
    pub panics: Vec<Panic>,
    /// The name of the component of each panic in `panics` that replaced a component (in the same order; `Element` for an
    /// element that is no component). The rescue of a lock program names it (ADR 0117, #309).
    pub panic_components: Vec<String>,
    /// The paths of the pictures whose failure was warned about (W0017): each is warned about once.
    warned: BTreeSet<kachel_image::Key>,
    /// Whether a tree changed since the pictures were last released (#177): a settle walks the elements only then.
    changed: bool,
    /// Whether an element with an `on_load` was made: without one no element is walked for it (ADR 0091).
    has_on_load: bool,
    /// Whether a tree or a picture changed since `loads_due` last looked.
    look_for_loads: bool,
    /// What each `on_load` was last told: the pictures of its element, and whether they can be shown.
    told: HashMap<Birth, Told>,
    /// Test only: how many times the elements were walked to release the pictures.
    #[cfg(test)]
    release_walks: usize,
    /// The surfaces with damage since the last `take_damage` (ADR 0030), by surface.
    dirty: BTreeSet<usize>,
    /// The states that the previous generation kept (ADR 0034), until an instance of the same place takes them.
    carried: Vec<CarriedState>,
    /// The hand-overs of the surfaces so far (`surface_changes`): the tests count them, to check that a frame drawn
    /// without the program does not make one (#143).
    #[cfg(test)]
    pub(crate) walks: Cell<usize>,
}

impl<'s, 'a> Tree<'s, 'a> {
    pub fn new(runtime: &'s mut Runtime<'a>, program: &'a Program) -> Self {
        runtime.keep_changes();
        let assets = Assets::of(program);
        // The pictures of computed paths are read on the worker, which keeps the loop busy and wakes it (#177).
        let (jobs, wake) = runtime.background();
        assets.images.borrow_mut().connect(jobs, wake);
        assets.images.borrow_mut().set_places(runtime.picture_places());
        let packages = package_scopes(runtime.session_ref());
        Tree {
            runtime,
            program,
            assets,
            entries: Vec::new(),
            births: Vec::new(),
            born: 0,
            free: Vec::new(),
            scopes: Vec::new(),
            packages,
            owners: HashMap::new(),
            users: HashMap::new(),
            key_context: None,
            root: usize::MAX,
            panics: Vec::new(),
            panic_components: Vec::new(),
            warned: BTreeSet::new(),
            changed: true,
            has_on_load: false,
            look_for_loads: false,
            told: HashMap::new(),
            #[cfg(test)]
            release_walks: 0,
            dirty: BTreeSet::new(),
            carried: Vec::new(),
            #[cfg(test)]
            walks: Cell::new(0),
        }
    }

    /// The session of the interpreter, through which the tree reads and writes its signals.
    fn session(&mut self) -> &mut Session<'a> {
        self.runtime.session()
    }

    /// The session, for the reads that need no `&mut`.
    fn session_ref(&self) -> &Session<'a> {
        self.runtime.session_ref()
    }

    /// The runtime of the tree, on which a shell runs its loop (`Shell`, ADR 0030).
    pub fn runtime(&mut self) -> &mut Runtime<'a> {
        &mut *self.runtime
    }

    /// Runs the event loop until nothing is pending (a fake clock stops at its end), and settles the tree after each turn.
    /// Returns the panics of the callbacks that ran (ADR 0025).
    pub fn run_pending(&mut self) -> Vec<Panic> {
        self.runtime.run_pending();
        self.settle();
        self.runtime.take_panics()
    }

    /// Builds the tree of the root component, with the props given (`None` for a prop left out, which takes its default).
    pub fn build_root(&mut self, component: &Component, given: Vec<(Arc<str>, Option<Owned>)>) {
        self.build_root_as(component, None, given);
    }

    /// `build_root` for the component instance `instance` of a monomorphized program (70-D), or for the component's function
    /// when `None` (the interpreter, and a component without type variables).
    pub fn build_root_as(
        &mut self,
        component: &Component,
        instance: Option<usize>,
        given: Vec<(Arc<str>, Option<Owned>)>,
    ) {
        let sources = given.into_iter().filter_map(|(name, value)| value.map(|v| (name, Source::Given(v)))).collect();
        self.root = self.instance(component, instance, sources, usize::MAX);
        self.settle();
    }

    // ----- the arena -------------------------------------------------------------------------------------------

    fn alloc(&mut self, entry: Entry) -> Idx {
        self.born += 1;
        match self.free.pop() {
            Some(idx) => {
                self.entries[idx] = entry;
                self.births[idx] = self.born;
                idx
            }
            None => {
                self.entries.push(entry);
                self.births.push(self.born);
                self.entries.len() - 1
            }
        }
    }

    /// Whether the node of `birth` is still in the tree.
    pub(crate) fn lives(&self, birth: Birth) -> bool {
        self.births.get(birth.slot) == Some(&birth.number)
    }

    /// The element `idx` stops using its prop signals `ids`. The signals that another element still uses stay, and the
    /// owner of a signal moves to that element when it was this one. Returns the signals that no element uses any more.
    fn unuse(&mut self, idx: Idx, ids: &[NodeId]) -> Vec<NodeId> {
        let mut last = Vec::new();
        for id in ids {
            let Some(users) = self.users.get_mut(id) else {
                last.push(*id);
                continue;
            };
            users.retain(|(user, _)| *user != idx);
            match users.last().copied() {
                Some((other, scope)) => {
                    if matches!(self.owners.get(id), Some(Owner { target: Target::Prop(p), .. }) if *p == idx) {
                        self.owners.insert(*id, Owner { scope, target: Target::Prop(other) });
                    }
                }
                None => {
                    self.users.remove(id);
                    last.push(*id);
                }
            }
        }
        last
    }

    /// Releases signals: the session destroys them, and the tree forgets whom they belong to.
    fn release(&mut self, ids: &[NodeId]) {
        for id in ids {
            self.owners.remove(id);
        }
        self.session().release(ids);
    }

    /// Releases the signals made since `mark`, when a build is abandoned. They also leave the log: a component around the
    /// abandoned one would take them for its own (#163).
    fn release_since(&mut self, mark: usize) {
        let ids: Vec<NodeId> = self.session().made_since(mark).into_iter().map(|(id, _)| id).collect();
        self.release(&ids);
        self.session().forget_made(mark);
    }

    /// Destroys the entry at `idx` and everything below it, releasing what it owns.
    fn destroy(&mut self, idx: Idx) {
        let entry = std::mem::replace(&mut self.entries[idx], Entry::Free);
        match entry {
            Entry::Free => {
                self.entries[idx] = Entry::Free;
                return;
            }
            Entry::Element { props, children, .. } => {
                let ids: Vec<NodeId> = props.iter().map(|(_, id)| *id).collect();
                let last = self.unuse(idx, &ids);
                self.release(&last);
                for child in children {
                    self.destroy(child);
                }
            }
            Entry::Instance { scope } => {
                let root = self.scopes[scope].root;
                self.destroy(root);
                let owned = std::mem::take(&mut self.scopes[scope].owned);
                self.release(&owned);
                self.session().release_owner(scope);
                self.scopes[scope].alive = false;
            }
            Entry::Region { groups, ids, .. } => {
                self.release(&ids);
                for group in groups {
                    self.destroy_group(group);
                }
            }
            Entry::Error { .. } => {}
        }
        self.births[idx] = 0;
        self.free.push(idx);
    }

    fn destroy_group(&mut self, group: Group) {
        self.release(&group.owned);
        for child in group.children {
            self.destroy(child);
        }
    }

    /// The signals of the subtree at `idx`: its bindings, its regions' selectors and items, the signals of the groups and
    /// of the instances below it. The signals of a scope that are not in here are its own.
    fn owned_by(&self, idx: Idx, out: &mut Vec<NodeId>) {
        match &self.entries[idx] {
            Entry::Free | Entry::Error { .. } => {}
            Entry::Element { props, children, .. } => {
                out.extend(props.iter().map(|(_, id)| *id));
                for child in children {
                    self.owned_by(*child, out);
                }
            }
            Entry::Instance { scope } => {
                out.extend(self.scopes[*scope].owned.iter().copied());
                self.owned_by(self.scopes[*scope].root, out);
            }
            Entry::Region { groups, ids, .. } => {
                out.extend(ids.iter().copied());
                for group in groups {
                    out.extend(group.owned.iter().copied());
                    for child in &group.children {
                        self.owned_by(*child, out);
                    }
                }
            }
        }
    }

    // ----- building ---------------------------------------------------------------------------------------------

    /// The instance of `component` with the props of `sources`. Its body runs here, once. A panic while its props or its
    /// body are computed replaces the instance with an error node (ADR 0023). `instance` is the component instance the
    /// session calls (70-D), `None` for the component's function.
    fn instance(
        &mut self,
        component: &Component,
        instance: Option<usize>,
        sources: Vec<(Arc<str>, Source)>,
        surface: usize,
    ) -> Idx {
        let scope = self.scopes.len();
        self.scopes.push(ScopeData {
            component: component.name.to_string(),
            keyed: self.key_context.clone(),
            alive: true,
            root: usize::MAX,
            props: Vec::new(),
            declared: Vec::new(),
            owned: Vec::new(),
            surface,
            fresh: Cell::new(true),
        });
        let mark = self.session().made_mark();
        match self.body(component, instance, sources, scope) {
            Ok(root) => {
                let mut claimed = Vec::new();
                self.owned_by(root, &mut claimed);
                let made: Vec<(NodeId, Option<kachel_ir::Declared>)> = self.session().made_since(mark);
                let data = &mut self.scopes[scope];
                data.owned = made.iter().map(|(id, _)| *id).filter(|id| !claimed.contains(id)).collect();
                data.declared = made
                    .iter()
                    .filter(|(id, _)| !claimed.contains(id))
                    .filter_map(|(id, d)| {
                        d.as_ref().map(|d| (d.name.clone(), *id, d.derived, d.schema.clone(), d.ty.clone()))
                    })
                    .collect();
                data.root = root;
            }
            Err(panic) => {
                self.release_since(mark);
                self.panics.push(panic.clone());
                self.panic_components.push(component.name.to_string());
                let at = format!("{}:{}:{}", panic.file, panic.span.start.line, panic.span.start.col);
                let error = self.alloc(Entry::Error {
                    component: component.name.to_string(),
                    code: panic.code,
                    message: panic.message.clone(),
                    at,
                    fresh: Cell::new(true),
                });
                let data = &mut self.scopes[scope];
                data.props.clear();
                data.declared.clear();
                data.owned.clear();
                data.root = error;
            }
        }
        self.alloc(Entry::Instance { scope })
    }

    /// The body of an instance: its props become cells, then the body runs. Returns the root of its tree.
    fn body(
        &mut self,
        component: &Component,
        instance: Option<usize>,
        mut sources: Vec<(Arc<str>, Source)>,
        scope: usize,
    ) -> Result<Idx, Panic> {
        let mut record = Vec::with_capacity(component.props.len());
        let mut props = Vec::with_capacity(component.props.len());
        for prop in &component.props {
            let position = sources.iter().position(|(label, _)| *label == prop.name);
            let source = position.map(|p| sources.remove(p).1);
            let binding = match &source {
                Some(Source::Binding { id, owner }) => Some((*id, *owner)),
                _ => None,
            };
            let value = match source {
                Some(Source::Given(v)) => v,
                Some(Source::Binding { id, .. }) => self.session().peek(id)?,
                None => {
                    let default = prop.default.expect("an omitted prop has a default");
                    self.session().call(scope, default, Vec::new())?
                }
            };
            let cell = self.session().new_cell(value);
            if let Some((id, owner)) = binding {
                self.owners.insert(id, Owner { scope: owner, target: Target::Sink { cell, scope } });
            }
            record.push((prop.name.clone(), owned_signal(cell)));
            props.push((prop.name.clone(), cell));
        }
        self.scopes[scope].props = props;
        let arg = owned_record(record);
        let body = self.session().call_component(scope, component.function, instance, vec![arg])?;
        self.child(&body, scope)
    }

    /// A child of an element or of a body: an element, or a region.
    fn child(&mut self, value: &Owned, scope: usize) -> Result<Idx, Panic> {
        match element_or_region(value) {
            ElementOrRegion::Element(element) => self.element(element, scope),
            ElementOrRegion::Region(region) => self.region(region, scope),
        }
    }

    fn element(&mut self, element: &ElementValue, scope: usize) -> Result<Idx, Panic> {
        let used = match element.kind {
            ElementKind::Component(function) => Some((function, None)),
            ElementKind::ComponentInstance { function, instance } => Some((function, Some(instance))),
            _ => None,
        };
        if let Some((function, instance)) = used {
            let program = self.program;
            let def = program
                .components
                .iter()
                .find(|c| c.function == function)
                .expect("a component element names a component of the program");
            let mut sources = Vec::with_capacity(element.props.len());
            for (label, value) in &element.props {
                let id = signal_of(value);
                // A prop that panics belongs to the body that set it.
                self.session().peek(id)?;
                sources.push((label.clone(), Source::Binding { id, owner: scope }));
            }
            return Ok(self.instance(def, instance, sources, self.scopes[scope].surface));
        }
        let mut props = Vec::with_capacity(element.props.len());
        for (label, value) in &element.props {
            let id = signal_of(value);
            self.session().peek(id)?;
            props.push((label.clone(), id));
        }
        let mut children = Vec::with_capacity(element.children.len());
        for child in &element.children {
            children.push(self.child(child, scope)?);
        }
        // The props point at the element, which is allocated first (`Target::Prop`).
        let ids: Vec<NodeId> = props.iter().map(|(_, id)| *id).collect();
        self.has_on_load |= props.iter().any(|(label, _)| &**label == "on_load");
        let idx = self.alloc(Entry::Element { kind: element.kind, props, children, fresh: Cell::new(true) });
        for id in ids {
            self.owners.insert(id, Owner { scope, target: Target::Prop(idx) });
            self.users.entry(id).or_default().push((idx, scope));
        }
        Ok(idx)
    }

    fn region(&mut self, region: &Region, scope: usize) -> Result<Idx, Panic> {
        let (signal, is_select) = match region {
            Region::Select { select, .. } => (*select, true),
            Region::Each { items, .. } => (*items, false),
        };
        let idx =
            self.alloc(Entry::Region { scope, region: Rc::new(region.clone()), groups: Vec::new(), ids: vec![signal] });
        let target = if is_select { Target::Select(idx) } else { Target::Items(idx) };
        self.owners.insert(signal, Owner { scope, target });
        let built = match region {
            Region::Select { select, branches, span } => {
                self.select_group(*select, branches, *span, scope).map(|g| vec![g])
            }
            Region::Each { items, key, body, key_span, span } => {
                self.each_groups(*items, key, body, *key_span, *span, scope)
            }
        };
        match built {
            Ok(groups) => {
                self.set_groups(idx, groups);
                Ok(idx)
            }
            Err(panic) => {
                self.entries[idx] = Entry::Free;
                self.births[idx] = 0;
                self.free.push(idx);
                Err(panic)
            }
        }
    }

    /// The branch that a selector gives, built now: its key is the index, its item the value the branch binds.
    fn select_group(&mut self, select: NodeId, branches: &[Owned], span: Span, scope: usize) -> Result<Group, Panic> {
        let (index, value) = selection(&self.session().peek(select)?);
        self.group(&branches[index], vec![value.clone()], span, owned_int(index as i64), value, scope)
    }

    /// The items of a `for`, each built now. Two items with the same key are E0508.
    #[allow(clippy::too_many_arguments)]
    fn each_groups(
        &mut self,
        items: NodeId,
        key: &Owned,
        body: &Owned,
        key_span: Span,
        span: Span,
        scope: usize,
    ) -> Result<Vec<Group>, Panic> {
        let source = self.session().peek(items)?;
        let mut keyed: Vec<(Owned, Owned)> = Vec::new();
        for item in self.session().items(&source) {
            let k = self.session().call_closure(scope, key, vec![item.clone()], key_span)?;
            if keyed.iter().any(|(other, _)| *other == k) {
                return Err(self.session().duplicate_key(key, key_span));
            }
            keyed.push((k, item));
        }
        let mut groups = Vec::with_capacity(keyed.len());
        for (k, item) in keyed {
            groups.push(self.item_group(body, item, k, span, scope)?);
        }
        Ok(groups)
    }

    /// One item of a `for`: built with its key as the context of its instances.
    fn item_group(&mut self, body: &Owned, item: Owned, key: Owned, span: Span, scope: usize) -> Result<Group, Panic> {
        let shown = self.session().show(&key);
        let saved = self.key_context.replace(shown);
        let built = self.signal_group(body, item, key, span, scope);
        self.key_context = saved;
        built
    }

    /// An item whose body reads it as a signal: its cell is made first, and the group owns it. A failure releases it.
    fn signal_group(
        &mut self,
        body: &Owned,
        item: Owned,
        key: Owned,
        span: Span,
        scope: usize,
    ) -> Result<Group, Panic> {
        let mark = self.session().made_mark();
        let cell = self.session().new_cell(item.clone());
        match self.group(body, vec![owned_signal(cell)], span, key, item, scope) {
            Ok(mut group) => {
                group.owned.push(cell);
                group.cell = Some(cell);
                Ok(group)
            }
            Err(panic) => {
                self.release_since(mark);
                Err(panic)
            }
        }
    }

    /// A group: the children that a closure gives, with the signals made for them. A failure releases what was made.
    fn group(
        &mut self,
        closure: &Owned,
        args: Vec<Owned>,
        span: Span,
        key: Owned,
        item: Owned,
        scope: usize,
    ) -> Result<Group, Panic> {
        let mark = self.session().made_mark();
        let kids = match self.session().call_closure(scope, closure, args, span) {
            Ok(kids) => kids,
            Err(panic) => {
                self.release_since(mark);
                return Err(panic);
            }
        };
        let list = kids.elements();
        let mut children = Vec::with_capacity(list.len());
        for child in &list {
            match self.child(child, scope) {
                Ok(idx) => children.push(idx),
                Err(panic) => {
                    // The children built so far are destroyed with what they own; the rest is released below.
                    for built in children {
                        self.destroy(built);
                    }
                    self.release_since(mark);
                    return Err(panic);
                }
            }
        }
        let mut claimed = Vec::new();
        for child in &children {
            self.owned_by(*child, &mut claimed);
        }
        let owned = self
            .session_ref()
            .made_since(mark)
            .into_iter()
            .map(|(id, _)| id)
            .filter(|id| !claimed.contains(id))
            .collect();
        Ok(Group { key, item, cell: None, children, owned })
    }

    // ----- settling ---------------------------------------------------------------------------------------------

    /// Brings the tree up to date with the signals that changed: flushes the runtime, and applies each changed binding to
    /// its owner, until nothing changes. A failure replaces the scope that owns the binding (ADR 0023), but only when nothing
    /// is left to apply: a binding in the branch of an `if` or the item of a `for` runs once more in the flush that also ends
    /// its branch, so `if option.is_some(x) then` must have removed it before its failure counts (#404).
    pub fn settle(&mut self) {
        let loaded = self.assets.images.borrow_mut().take_loaded();
        if !loaded.is_empty() {
            self.images_loaded(&loaded);
        }
        let mut pending = self.runtime.take_changed();
        let mut failed: Vec<(NodeId, usize, Panic)> = Vec::new();
        loop {
            let flushed = self.session().flush();
            pending.extend(flushed);
            if pending.is_empty() {
                if failed.is_empty() {
                    break;
                }
                for (id, scope, panic) in std::mem::take(&mut failed) {
                    if self.session().is_live(id) && self.scopes[scope].alive {
                        self.fail(scope, panic);
                    }
                }
                continue;
            }
            // A change is in the trees: the pictures are released once they have settled (A8).
            self.changed = true;
            self.look_for_loads = true;
            for id in std::mem::take(&mut pending) {
                if !self.session().is_live(id) {
                    continue;
                }
                let Some(owner) = self.owners.get(&id).copied() else {
                    continue;
                };
                if !self.scopes[owner.scope].alive {
                    continue;
                }
                // A change in a tree damages the surface of its owner (SPEC 10.4, ADR 0030).
                let surface = self.scopes[owner.scope].surface;
                if surface != usize::MAX {
                    self.dirty.insert(surface);
                }
                // What the signal did before in this settling is out of date.
                failed.retain(|(other, _, _)| *other != id);
                let outcome = match owner.target {
                    Target::Prop(idx) => self.session().peek(id).map(|_| self.mark_element_fresh(idx)),
                    Target::Sink { cell, scope } => self.session().peek(id).map(|v| {
                        self.session().write(cell, v);
                        self.scopes[scope].fresh.set(true);
                    }),
                    Target::Select(region) => self.rebuild_select(region),
                    Target::Items(region) => self.reconcile(region),
                };
                if let Err(panic) = outcome {
                    failed.push((id, owner.scope, panic));
                }
            }
        }
        self.release_pictures();
        // No build is running here, so every signal has its owner. A log that is kept would grow for as long as the
        // shell runs.
        self.session().forget_made(0);
    }

    /// Whether the program uses `font`: its `fonts/` directory is watched then (M7-13).
    pub fn uses_fonts(&self) -> bool {
        self.assets.fonts.is_used()
    }

    /// The root the computed picture paths are relative to (M7-12).
    pub fn picture_root(&self) -> std::path::PathBuf {
        self.assets.images.borrow().root().to_path_buf()
    }

    /// The fixed picture paths of the program, as written (M7-12).
    pub fn fixed_picture_paths(&self) -> Vec<String> {
        self.assets.images.borrow().fixed_paths().map(str::to_string).collect()
    }

    /// The file of the computed picture at `path` (as written).
    pub fn picture_file(&self, path: &str) -> std::path::PathBuf {
        self.assets.images.borrow().file(path)
    }

    /// The computed picture paths held, as written: the directories of their files are watched (M7-12).
    pub fn computed_picture_paths(&self) -> Vec<String> {
        self.assets.images.borrow().computed_paths()
    }

    /// The file of a computed picture was written: it is read again, and the old picture stays until the new one is
    /// ready. A failure of it is warned about again (W0017, M7-12).
    pub fn reread_picture(&mut self, path: &str) {
        self.warned.remove(&kachel_image::Key::Path(path.to_string()));
        self.assets.images.borrow_mut().reread(path);
    }

    /// The computed pictures are read when a frame has said how large they are shown (ADR 0091).
    pub fn read_pictures_by_need(&self) {
        self.assets.images.borrow_mut().read_by_need();
    }

    /// What a frame needs of the computed pictures: those not read yet, or kept too small, are read.
    pub fn need_pictures(&self, wants: &[(String, kachel_image::Need)]) {
        let mut images = self.assets.images.borrow_mut();
        for (path, need) in wants {
            images.need(path, *need);
        }
    }

    /// The computed pictures to hand on to the next generation (M7-12).
    pub fn carry_pictures(&self) -> Vec<(kachel_image::Key, kachel_image::State)> {
        self.assets.images.borrow().carried()
    }

    /// Takes the pictures of the previous generation (M7-12).
    pub fn adopt_pictures(&mut self, pictures: Vec<(kachel_image::Key, kachel_image::State)>) {
        self.assets.images.borrow_mut().carry(pictures);
    }

    /// Test only: how many times the elements were walked to release the pictures.
    #[cfg(test)]
    pub fn release_walks(&self) -> usize {
        self.release_walks
    }

    /// Pictures of computed paths were read: the elements that show one of them are handed over again, and their
    /// surfaces have damage. No binding runs for it, so no handler or `derived` value is involved (#177).
    fn images_loaded(&mut self, loaded: &[kachel_image::Loaded]) {
        self.changed = true;
        self.look_for_loads = true;
        // A picture that cannot be read is said so once for its path (W0017, M7-12).
        for picture in loaded {
            if let Some(reason) = &picture.failed {
                if self.warned.insert(picture.key.clone()) {
                    kachel_ir::logged_eprintln!("warning[W0017]: cannot show {}: {reason}", picture_name(&picture.key));
                }
            }
        }
        let paths: Vec<kachel_image::Key> = loaded.iter().map(|picture| picture.key.clone()).collect();
        for surface in self.surface_roots() {
            let mut shown = false;
            for idx in self.elements_of(self.scopes[surface].root) {
                if self.shown_by(idx).iter().any(|path| paths.contains(path)) {
                    if let Entry::Element { fresh, .. } = &self.entries[idx] {
                        fresh.set(true);
                    }
                    shown = true;
                }
            }
            if shown {
                self.dirty.insert(surface);
            }
        }
    }

    /// The `on_load` handlers to call now, each with its element's outcome (ADR 0091): `Ok` when every picture of the element
    /// can be shown, or the first reason why one cannot. An element whose pictures are not all known yet waits. A handler is
    /// called again only when the paths or the outcome change, not when a file is read again.
    pub(crate) fn loads_due(&mut self) -> Vec<(Birth, Owned, Result<(), String>)> {
        if !std::mem::take(&mut self.look_for_loads) || !self.has_on_load {
            return Vec::new();
        }
        let mut due = Vec::new();
        let mut before_all = std::mem::take(&mut self.told);
        let mut told = HashMap::new();
        for surface in self.surface_roots() {
            for idx in self.elements_of(self.scopes[surface].root) {
                let Entry::Element { props, .. } = &self.entries[idx] else {
                    continue;
                };
                let Some((_, id)) = props.iter().find(|(label, _)| &**label == "on_load") else {
                    continue;
                };
                let Ok(handler) = self.session_ref().peek(*id) else {
                    continue;
                };
                let birth = Birth { slot: idx, number: self.births[idx] };
                let before = before_all.remove(&birth);
                let paths = self.shown_by(idx);
                let images = self.assets.images.borrow();
                let known: Option<Vec<_>> = paths.iter().map(|key| images.outcome_of(key)).collect();
                let Some(outcomes) = known.filter(|_| !paths.is_empty()) else {
                    told.extend(before.map(|before| (birth, before)));
                    continue;
                };
                let now = (paths, outcomes.into_iter().collect::<Result<(), String>>());
                if before.as_ref() != Some(&now) {
                    due.push((birth, handler, now.1.clone()));
                }
                told.insert(birth, now);
            }
        }
        // An element that is gone is forgotten.
        self.told = told;
        due
    }

    /// Frees the pictures that no element of the trees shows any more (#177): the paths the elements show are kept.
    fn release_pictures(&mut self) {
        let held = {
            let images = self.assets.images.borrow();
            images.computed_held() + images.pixels_held()
        };
        if !std::mem::take(&mut self.changed) || held == 0 {
            return;
        }
        #[cfg(test)]
        {
            self.release_walks += 1;
        }
        let mut roots: Vec<Idx> = self.surface_roots().into_iter().map(|s| self.scopes[s].root).collect();
        if self.root != usize::MAX {
            roots.push(self.root);
        }
        let shown: BTreeSet<kachel_image::Key> =
            roots.into_iter().flat_map(|root| self.elements_of(root)).flat_map(|idx| self.shown_by(idx)).collect();
        let mut images = self.assets.images.borrow_mut();
        images.release(|path| shown.contains(&kachel_image::Key::Path(path.to_string())));
        images.release_pixels(|number| shown.contains(&kachel_image::Key::Pixels(number)));
    }

    /// The roots of the trees of the live surfaces: the scopes of the surfaces (a surface is its own scope, ADR 0030).
    fn surface_roots(&self) -> Vec<usize> {
        (0..self.scopes.len()).filter(|&s| self.scopes[s].surface == s && self.scopes[s].alive).collect()
    }

    /// The elements of the tree below `idx`, through its instances and regions, in order.
    fn elements_of(&self, idx: Idx) -> Vec<Idx> {
        let mut out = Vec::new();
        self.collect_elements(idx, &mut out);
        out
    }

    fn collect_elements(&self, idx: Idx, out: &mut Vec<Idx>) {
        match &self.entries[idx] {
            Entry::Free | Entry::Error { .. } => {}
            Entry::Element { children, .. } => {
                out.push(idx);
                for child in children {
                    self.collect_elements(*child, out);
                }
            }
            Entry::Instance { scope } => self.collect_elements(self.scopes[*scope].root, out),
            Entry::Region { groups, .. } => {
                for group in groups {
                    for child in &group.children {
                        self.collect_elements(*child, out);
                    }
                }
            }
        }
    }

    /// The pictures that the element at `idx` shows, by key, from its props as they are now. Not cached: a release reads
    /// them before the next hand-over, and a cache would still name the picture of the last state (`on_load` would then
    /// read the shown one again).
    fn shown_by(&self, idx: Idx) -> Vec<kachel_image::Key> {
        let Entry::Element { props, .. } = &self.entries[idx] else {
            return Vec::new();
        };
        let values: Vec<(Arc<str>, Owned)> = props
            .iter()
            .map(|(label, id)| (label.clone(), self.session_ref().peek(*id).unwrap_or_else(|_| owned_unit())))
            .collect();
        crate::paint::shown_keys(&values)
    }

    /// How many pictures the loader holds (the tests of the freeing count them).
    #[cfg(test)]
    pub(crate) fn pictures_held(&self) -> usize {
        self.assets.images.borrow().held()
    }

    /// Whether a picture of a computed path is being read: the loop of the program is not idle then (#177).
    pub fn images_loading(&self) -> bool {
        self.assets.images.borrow().loading()
    }

    /// The device's texture size is known (M7-12): the computed pictures larger than it fail, and are said so. Returns
    /// whether a picture failed now.
    pub fn set_texture_limit(&mut self, limit: u32) -> bool {
        let failed = self.assets.images.borrow_mut().set_texture_limit(limit);
        self.images_loaded(&failed);
        !failed.is_empty()
    }

    /// Waits for the worker's result of a picture being read, without taking it: `settle` takes it (#177).
    pub fn wait_pictures(&self) {
        self.assets.images.borrow_mut().wait_loading();
    }

    /// The data of the element at `idx` changed: it is handed over again at the next frame.
    fn mark_element_fresh(&self, idx: Idx) {
        if let Entry::Element { fresh, .. } = &self.entries[idx] {
            fresh.set(true);
        }
    }

    /// The selector of an `if` or `match` changed: the branch is rebuilt if its index or its value changed.
    fn rebuild_select(&mut self, idx: Idx) -> Result<(), Panic> {
        let (scope, region) = self.region_of(idx);
        let Region::Select { select, branches, span } = &*region else {
            unreachable!("a selector belongs to a select region")
        };
        let (index, value) = selection(&self.session().peek(*select)?);
        let current = match &self.entries[idx] {
            Entry::Region { groups, .. } => groups.first().map(|g| (g.key.clone(), g.item.clone())),
            _ => unreachable!("a region entry"),
        };
        if current == Some((owned_int(index as i64), value.clone())) {
            return Ok(());
        }
        // The new branch is built before the old one is destroyed: both may use the same element values (#412).
        let old = self.take_groups(idx);
        let built = self.group(&branches[index], vec![value.clone()], *span, owned_int(index as i64), value, scope);
        for group in old {
            self.destroy_group(group);
        }
        let group = built?;
        self.set_groups(idx, vec![group]);
        Ok(())
    }

    /// The items of a `for` changed: the items keep their instance when their key and value are equal, a new key is built,
    /// and a key that is gone is destroyed (SPEC 10.2).
    fn reconcile(&mut self, idx: Idx) -> Result<(), Panic> {
        let (scope, region) = self.region_of(idx);
        let Region::Each { items, key, body, key_span, span } = &*region else {
            unreachable!("an items binding belongs to a for region")
        };
        let source = self.session().peek(*items)?;
        let mut keyed: Vec<(Owned, Owned)> = Vec::new();
        for item in self.session().items(&source) {
            let k = self.session().call_closure(scope, key, vec![item.clone()], *key_span)?;
            if keyed.iter().any(|(other, _)| *other == k) {
                let panic = self.session().duplicate_key(key, *key_span);
                return Err(panic);
            }
            keyed.push((k, item));
        }
        let mut old: Vec<Option<Group>> = self.take_groups(idx).into_iter().map(Some).collect();
        let mut groups: Vec<Group> = Vec::with_capacity(keyed.len());
        for (k, item) in keyed {
            let found = old.iter().position(|g| g.as_ref().is_some_and(|g| g.key == k));
            if let Some(p) = found {
                let mut kept = old[p].take().expect("the group is there");
                if kept.item == item {
                    groups.push(kept);
                    continue;
                }
                // The key is kept and the item changed: an item read as a signal is updated, so its instance stays.
                if let Some(cell) = kept.cell {
                    self.session().write(cell, item.clone());
                    kept.item = item;
                    groups.push(kept);
                    continue;
                }
                self.destroy_group(kept);
            }
            match self.item_group(body, item, k, *span, scope) {
                Ok(group) => groups.push(group),
                Err(panic) => {
                    // Keep what is built, so that the failing scope releases it with its tree.
                    let mut rest: Vec<Group> = groups;
                    rest.extend(old.into_iter().flatten());
                    self.set_groups(idx, rest);
                    return Err(panic);
                }
            }
        }
        for group in old.into_iter().flatten() {
            self.destroy_group(group);
        }
        self.set_groups(idx, groups);
        Ok(())
    }

    fn region_of(&self, idx: Idx) -> (usize, Rc<Region>) {
        match &self.entries[idx] {
            Entry::Region { scope, region, .. } => (*scope, region.clone()),
            _ => unreachable!("a region entry"),
        }
    }

    fn take_groups(&mut self, idx: Idx) -> Vec<Group> {
        match &mut self.entries[idx] {
            Entry::Region { groups, .. } => std::mem::take(groups),
            _ => unreachable!("a region entry"),
        }
    }

    fn set_groups(&mut self, idx: Idx, new: Vec<Group>) {
        if let Entry::Region { groups, .. } = &mut self.entries[idx] {
            *groups = new;
        }
    }

    /// A component panicked: its tree is replaced by an error node (ADR 0023). The bindings, memos and regions that the
    /// scope owns go with its tree, so that none of them writes a signal of a destroyed child. Its cells (its props and its
    /// `state`) stay until it is destroyed.
    fn fail(&mut self, scope: usize, panic: Panic) {
        if !self.scopes[scope].alive {
            return;
        }
        self.panics.push(panic.clone());
        self.panic_components.push(self.scopes[scope].component.clone());
        let old = self.scopes[scope].root;
        self.destroy(old);
        let data = &mut self.scopes[scope];
        data.declared.retain(|declared| !declared.2);
        let mut cells: Vec<NodeId> = data.props.iter().map(|(_, id)| *id).collect();
        cells.extend(data.declared.iter().map(|declared| declared.1));
        let owned = std::mem::take(&mut data.owned);
        let (kept, gone): (Vec<NodeId>, Vec<NodeId>) = owned.into_iter().partition(|id| cells.contains(id));
        data.owned = kept;
        self.release(&gone);
        let at = format!("{}:{}:{}", panic.file, panic.span.start.line, panic.span.start.col);
        let root = self.alloc(Entry::Error {
            component: self.scopes[scope].component.clone(),
            code: panic.code,
            message: panic.message.clone(),
            at,
            fresh: Cell::new(true),
        });
        self.scopes[scope].root = root;
    }

    // ----- paths, scene and state ------------------------------------------------------------------------------

    /// The child instances directly below the tree at `idx`, in order (not the instances below them).
    fn child_scopes(&self, idx: Idx, out: &mut Vec<usize>) {
        match &self.entries[idx] {
            Entry::Free | Entry::Error { .. } => {}
            Entry::Element { children, .. } => {
                for child in children {
                    self.child_scopes(*child, out);
                }
            }
            Entry::Instance { scope } => out.push(*scope),
            Entry::Region { groups, .. } => {
                for group in groups {
                    for child in &group.children {
                        self.child_scopes(*child, out);
                    }
                }
            }
        }
    }

    /// The path of every live instance: the names from the root, with `[key]` for an instance built by a `for`, or
    /// `[i]` (0-based) when its parent has several instances of its name (SPEC 10.2).
    /// The scopes at the top of the paths of a tree whose root is `idx`: the instance itself, or the instances directly below
    /// an element root (a bar whose root is `Row { Bar {} }`, ADR 0030).
    fn root_scopes(&self, idx: Idx, out: &mut Vec<usize>) {
        match self.entries.get(idx) {
            Some(Entry::Instance { scope }) => out.push(*scope),
            Some(_) => self.child_scopes(idx, out),
            None => {}
        }
    }

    fn paths(&self) -> Vec<String> {
        let mut paths = vec![String::new(); self.scopes.len()];
        // The roots: the tree of `build_root`, and the root of each open surface (ADR 0030).
        let mut roots: Vec<usize> = Vec::new();
        self.root_scopes(self.root, &mut roots);
        for (scope, data) in self.scopes.iter().enumerate() {
            if data.alive && data.surface == scope {
                self.root_scopes(data.root, &mut roots);
            }
        }
        for scope in roots {
            self.assign_paths(scope, self.scopes[scope].component.clone(), &mut paths);
        }
        paths
    }

    fn assign_paths(&self, scope: usize, path: String, paths: &mut Vec<String>) {
        paths[scope] = path.clone();
        let mut kids = Vec::new();
        self.child_scopes(self.scopes[scope].root, &mut kids);
        for &kid in &kids {
            let name = &self.scopes[kid].component;
            let same: Vec<usize> = kids.iter().copied().filter(|o| self.scopes[*o].component == *name).collect();
            let suffix = match &self.scopes[kid].keyed {
                Some(key) => format!("[{key}]"),
                None if same.len() > 1 => format!("[{}]", same.iter().position(|o| *o == kid).unwrap_or(0)),
                None => String::new(),
            };
            self.assign_paths(kid, format!("{path}/{name}{suffix}"), paths);
        }
    }

    /// The name of each signal the scene shows: `state P.x`, `derived P.x` and `prop P.label`, for the live scopes.
    fn signal_names(&self, paths: &[String]) -> HashMap<NodeId, String> {
        let mut names = HashMap::new();
        for (scope, data) in self.scopes.iter().enumerate() {
            if !data.alive || paths[scope].is_empty() {
                continue;
            }
            let path = &paths[scope];
            for (name, id, derived, _, _) in &data.declared {
                let kind = if *derived { "derived" } else { "state" };
                names.insert(*id, format!("{kind} {path}.{name}"));
            }
            for (label, id) in &data.props {
                names.insert(*id, format!("prop {path}.{label}"));
            }
        }
        for package in &self.packages {
            for (name, id, derived, _, _) in &package.declared {
                let kind = if *derived { "derived" } else { "state" };
                names.insert(*id, format!("{kind} {}.{name}", package.path));
            }
        }
        for (id, owner, name) in self.session_ref().sources() {
            if owner < self.scopes.len() && self.scopes[owner].alive && !paths[owner].is_empty() {
                names.insert(id, name);
            }
        }
        names
    }

    /// Adds the surface of a `shell.bar` whose root is `element` (ADR 0030). The root is built in a scope of its own, which
    /// owns the signals of the element. The surface has damage at once. Returns the surface: the index of its scope.
    pub fn add_surface(&mut self, element: &Owned) -> usize {
        self.changed = true;
        self.look_for_loads = true;
        let ElementOrRegion::Element(element) = element_or_region(element) else {
            unreachable!("a surface's root is an element")
        };
        let surface = self.scopes.len();
        self.scopes.push(ScopeData {
            component: String::new(),
            keyed: None,
            alive: true,
            root: usize::MAX,
            props: Vec::new(),
            declared: Vec::new(),
            owned: Vec::new(),
            surface,
            fresh: Cell::new(true),
        });
        let root = match self.element(element, surface) {
            Ok(root) => root,
            Err(panic) => {
                self.panics.push(panic.clone());
                let component = match element.kind {
                    ElementKind::Component(function) | ElementKind::ComponentInstance { function, .. } => self
                        .program
                        .components
                        .iter()
                        .find(|c| c.function == function)
                        .map_or_else(|| "Element".to_string(), |c| c.name.clone()),
                    _ => "Element".to_string(),
                };
                self.panic_components.push(component.clone());
                let at = format!("{}:{}:{}", panic.file, panic.span.start.line, panic.span.start.col);
                self.alloc(Entry::Error {
                    component,
                    code: panic.code,
                    message: panic.message.clone(),
                    at,
                    fresh: Cell::new(true),
                })
            }
        };
        self.scopes[surface].root = root;
        self.carry_into(surface);
        self.dirty.insert(surface);
        surface
    }

    /// Sets the states that the previous generation kept: the packages take theirs now (ADR 0090), and the instances built
    /// from now on take the ones of their place (ADR 0034).
    pub fn adopt(&mut self, states: Vec<CarriedState>) {
        self.carried = states;
        for package in 0..self.packages.len() {
            let PackageScope { path, declared } = &self.packages[package];
            let (path, declared) = (path.clone(), declared.clone());
            self.take_carried(&path, "", declared);
        }
        // Every package is there from the start: what it did not take has no place in this program.
        self.carried.retain(|c| !c.component.is_empty());
    }

    /// The states of the instances of the tree, by value, for the next generation (ADR 0034, ADR 0053 points 3 and 4): the
    /// states whose type reaches no closure, element or signal, and those that no instance has taken yet.
    pub fn carry_out(&self) -> Vec<CarriedState> {
        let paths = self.paths();
        let mut out = Vec::new();
        let instances = self.scopes.iter().zip(&paths).filter(|(data, path)| data.alive && !path.is_empty());
        let places = instances
            .map(|(data, path)| (path, data.component.as_str(), &data.declared))
            .chain(self.packages.iter().map(|package| (&package.path, "", &package.declared)));
        for (path, component, declared) in places {
            for (name, id, derived, _, ty) in declared {
                let (false, Some(printed)) = (*derived, ty) else {
                    continue;
                };
                let Ok(value) = self.session_ref().peek(*id) else {
                    continue;
                };
                // A closure is carried with its code: the evaluator keeps the code of the closures the value reaches (ADR 0053,
                // point 7). Only an element or a signal is never carried (ADR 0053, point 3).
                if kachel_ir::reach(value.info().ty()).element {
                    continue;
                }
                self.session_ref().hold_code(&value);
                out.push(CarriedState {
                    path: path.clone(),
                    component: component.to_string(),
                    name: name.to_string(),
                    fingerprint: kachel_ir::fingerprint(printed, value.info().ty()),
                    value,
                });
            }
        }
        out.extend(self.carried.iter().cloned());
        out
    }

    /// Gives the states the previous generation kept to the instances built from `from` on: a state is taken by the
    /// instance at the same path, of the same component, with the same name and the same fingerprint of its type (ADR 0034,
    /// ADR 0053 point 3). The words of the kept value get the type information of the new state, which is the one the
    /// cell holds now; the layouts are equal because the fingerprints are.
    fn carry_into(&mut self, from: usize) {
        if self.carried.is_empty() {
            return;
        }
        let paths = self.paths();
        for scope in from..self.scopes.len() {
            if !self.scopes[scope].alive || paths[scope].is_empty() {
                continue;
            }
            let component = self.scopes[scope].component.clone();
            let declared = self.scopes[scope].declared.clone();
            self.take_carried(&paths[scope], &component, declared);
        }
    }

    /// Gives the states `declared` of one place (an instance, or a package with an empty `component`) the values kept for it.
    fn take_carried(&mut self, path: &str, component: &str, declared: Vec<Declaration>) {
        for (name, id, derived, _, ty) in declared {
            let (false, Some(printed)) = (derived, ty) else {
                continue;
            };
            let Ok(current) = self.session_ref().peek(id) else {
                continue;
            };
            let info = current.info();
            let fingerprint = kachel_ir::fingerprint(&printed, info.ty());
            let at = self.carried.iter().position(|c| {
                c.path == path && c.component == component && c.name.as_str() == &*name && c.fingerprint == fingerprint
            });
            let Some(at) = at else {
                continue;
            };
            let kept = self.carried.remove(at);
            assert_eq!(kept.value.layout(), info.layout(), "kachel-ui: a carried state has another layout");
            // The evaluator decides whether this program can run the closures the value reaches (ADR 0053, point 8).
            // When it cannot, the value is dropped (and its pins with it), and the state keeps its initializer's value.
            let adopted = Owned::new(kept.value.into_words(), info);
            if self.session_ref().can_adopt(&adopted) {
                self.session().write(id, adopted);
            }
        }
    }

    /// Removes a surface: its tree is destroyed and the signals it owns are released (ADR 0030).
    pub fn remove_surface(&mut self, surface: usize) {
        self.changed = true;
        self.look_for_loads = true;
        let root = self.scopes[surface].root;
        if root != usize::MAX {
            self.destroy(root);
        }
        self.session().release_owner(surface);
        self.scopes[surface].alive = false;
        self.dirty.remove(&surface);
    }

    /// The surfaces that have damage since the last call, in order (SPEC 10.4): a binding of their tree changed, or they
    /// were just added.
    pub fn take_damage(&mut self) -> Vec<usize> {
        std::mem::take(&mut self.dirty).into_iter().collect()
    }

    /// Damages the surface `surface` again: its backend could not take the frame yet (ADR 0032).
    pub fn damage(&mut self, surface: usize) {
        self.dirty.insert(surface);
    }

    /// The tree of a surface with all its data, as a test reads it (see `snapshot`), with the facts of its nodes.
    #[cfg(test)]
    pub(crate) fn surface_snapshot(&self, surface: usize) -> (Node, Facts) {
        let (handed, facts) = self.walk(self.scopes[surface].root, true);
        (handed.into_node(), facts)
    }

    /// The tree as the layout and the painter see it: values read now, regions expanded. The facts of its nodes (the props,
    /// the bindings and the scope of a component) come with it, by identity.
    pub fn snapshot(&self) -> (Node, Facts) {
        let (handed, facts) = self.walk(self.root, true);
        (handed.into_node(), facts)
    }

    /// What the program hands over for the surface `surface` in a frame (ADR 0078): the shape of its tree, and the data of
    /// the nodes that changed since the last hand-over. The facts of its nodes come with it.
    pub fn surface_changes(&self, surface: usize) -> (Handed, Facts) {
        #[cfg(test)]
        self.walks.set(self.walks.get() + 1);
        self.walk(self.scopes[surface].root, false)
    }

    /// The tree below `idx` as `nodes` hands it over, with the facts of its nodes.
    fn walk(&self, idx: Idx, all: bool) -> (Handed, Facts) {
        let paths = self.paths();
        let names = self.signal_names(&paths);
        let mut out = Vec::new();
        let mut facts = Facts::default();
        self.nodes(idx, &paths, &names, "0", all, &mut out, &mut facts);
        (out.pop().expect("a surface has one root node"), facts)
    }

    /// The nodes of the entry at `idx` into `out`, and the facts of each into `facts`. `ident` is the identity of the entry
    /// (#112): the identity of its parent, `/` and its index among the entries of the parent. A region has no node of its
    /// own: its groups' children are its nodes, with the identities `ident[key]j` (the key of the group shown, `j` the index
    /// of the child in the group). The data of a node is handed over when `all` is set or when it changed since the last
    /// hand-over (`fresh`); a hand-over without `all` clears `fresh`. The facts are read for every node.
    #[allow(clippy::too_many_arguments)]
    fn nodes(
        &self,
        idx: Idx,
        paths: &[String],
        names: &HashMap<NodeId, String>,
        ident: &str,
        all: bool,
        out: &mut Vec<Handed>,
        facts: &mut Facts,
    ) {
        let birth = Birth { slot: idx, number: self.births[idx] };
        match &self.entries[idx] {
            Entry::Free => {}
            Entry::Element { kind, props, children, fresh } => {
                let values: Vec<(Arc<str>, Owned)> = props
                    .iter()
                    .map(|(label, id)| (label.clone(), self.session_ref().peek(*id).unwrap_or_else(|_| owned_unit())))
                    .collect();
                let mut kids = Vec::new();
                for (i, child) in children.iter().enumerate() {
                    self.nodes(*child, paths, names, &format!("{ident}/{i}"), all, &mut kids, facts);
                }
                let deps = self.deps_of(props, names);
                let changed = fresh.get();
                if !all {
                    fresh.set(false);
                }
                let pictures = crate::paint::image_states(&values, &self.assets);
                let data = (all || changed).then(|| {
                    Arc::new(NodeData {
                        kind: builtin_kind(*kind, &values),
                        look: Look::of_shown(&values, &self.assets, &pictures),
                        id: id_of(&values),
                        handlers: element_handlers(*kind, &values),
                    })
                });
                out.push(Handed { ident: Arc::from(ident), birth, data, children: kids });
                facts.insert(Arc::from(ident), Fact { props: values, deps, scope: None, images: pictures });
            }
            Entry::Instance { scope } => {
                let data = &self.scopes[*scope];
                let path = paths[*scope].clone();
                let values: Vec<(Arc<str>, Owned)> = data
                    .props
                    .iter()
                    .map(|(label, id)| (label.clone(), self.session_ref().peek(*id).unwrap_or_else(|_| owned_unit())))
                    .collect();
                let signals = |derived: bool| -> Vec<(Arc<str>, Owned)> {
                    data.declared
                        .iter()
                        .filter(|(_, _, d, _, _)| *d == derived)
                        .filter_map(|(name, id, _, _, _)| self.session_ref().peek(*id).ok().map(|v| (name.clone(), v)))
                        .collect()
                };
                let state = signals(false);
                let derived = signals(true);
                let mut kids = Vec::new();
                self.nodes(data.root, paths, names, &format!("{ident}/0"), all, &mut kids, facts);
                let component = NodeScope { id: *scope, component: data.component.clone(), path, state, derived };
                let changed = data.fresh.get();
                if !all {
                    data.fresh.set(false);
                }
                let node_data = (all || changed).then(|| {
                    Arc::new(NodeData {
                        kind: Kind::Component { component: component.component.clone() },
                        look: Look::default(),
                        id: None,
                        handlers: handlers_of(&values),
                    })
                });
                out.push(Handed { ident: Arc::from(ident), birth, data: node_data, children: kids });
                facts.insert(
                    Arc::from(ident),
                    Fact { props: values, deps: Vec::new(), scope: Some(component), images: Vec::new() },
                );
            }
            Entry::Region { groups, .. } => {
                for group in groups {
                    let shown = self.session_ref().show(&group.key);
                    for (j, child) in group.children.iter().enumerate() {
                        self.nodes(*child, paths, names, &format!("{ident}[{shown}]{j}"), all, out, facts);
                    }
                }
            }
            Entry::Error { component, code, message, at, fresh } => {
                facts.insert(
                    Arc::from(ident),
                    Fact { props: Vec::new(), deps: Vec::new(), scope: None, images: Vec::new() },
                );
                let changed = fresh.get();
                if !all {
                    fresh.set(false);
                }
                let data = (all || changed).then(|| {
                    Arc::new(NodeData {
                        kind: Kind::Error {
                            component: component.clone(),
                            code,
                            message: message.clone(),
                            at: at.clone(),
                        },
                        look: Look::default(),
                        id: None,
                        handlers: Handlers::default(),
                    })
                });
                out.push(Handed { ident: Arc::from(ident), birth, data, children: Vec::new() });
            }
        }
    }

    /// The current dependencies of each bound prop that has one, by the names of the signals they read.
    fn deps_of(&self, props: &[(Arc<str>, NodeId)], names: &HashMap<NodeId, String>) -> Vec<(Arc<str>, Vec<String>)> {
        props
            .iter()
            .filter_map(|(label, id)| {
                let deps: Vec<String> =
                    self.session_ref().deps(*id).into_iter().filter_map(|d| names.get(&d).cloned()).collect();
                (!deps.is_empty()).then(|| (label.clone(), deps))
            })
            .collect()
    }

    /// The number of timers the event loop has pending for this tree's sources (SPEC 9.1).
    pub fn pending_timers(&self) -> usize {
        self.session_ref().pending_timers()
    }

    /// The number of open processes of the program (SPEC 9.3).
    pub fn open_procs(&self) -> usize {
        self.session_ref().open_procs()
    }

    /// The declarations of the instance at `path`, or of the package with this path (ADR 0090). E0007 if there is neither.
    fn declared_at(&self, path: &str) -> Result<&[Declaration], StateError> {
        let paths = self.paths();
        paths
            .iter()
            .position(|p| p == path && !p.is_empty())
            .map(|scope| &self.scopes[scope].declared)
            .or_else(|| self.packages.iter().find(|package| package.path == path).map(|package| &package.declared))
            .map(Vec::as_slice)
            .ok_or_else(|| StateError { code: "E0007", message: format!("no component at `{path}`") })
    }

    /// The `state` and the `derived` values of the instance or the package at `path`, by name (`state.get`, ADR 0031).
    pub fn state_of(&self, path: &str) -> Result<(NamedValues, NamedValues), StateError> {
        let declared = self.declared_at(path)?;
        let values = |derived: bool| -> NamedValues {
            declared
                .iter()
                .filter(|(_, _, d, _, _)| *d == derived)
                .filter_map(|(name, id, _, _, _)| self.session_ref().peek(*id).ok().map(|v| (name.clone(), v)))
                .collect()
        };
        Ok((values(false), values(true)))
    }

    /// Sets the `state` named `name` of the instance or the package at `path` from the JSON text `json` (`--state`, SPEC 10.2), and
    /// settles the tree.
    pub fn set_state(&mut self, path: &str, name: &str, json: &str) -> Result<(), StateError> {
        let declared = self.declared_at(path)?.iter().find(|(n, _, _, _, _)| &**n == name).cloned();
        let (id, schema) = match declared {
            Some((_, id, false, Some(schema), _)) => (id, schema),
            Some((_, _, false, None, _)) => {
                return Err(StateError {
                    code: "E0008",
                    message: format!("the state `{name}` of `{path}` has no JSON form"),
                })
            }
            _ => return Err(StateError { code: "E0008", message: format!("no state `{name}` in `{path}`") }),
        };
        let value = kachel_ir::decode_value(self.program, &schema, json)
            .map_err(|message| StateError { code: "E0006", message: format!("`{path}.{name}`: {message}") })?;
        self.session().write(id, value);
        self.settle();
        Ok(())
    }
}

/// The package state of a program whose top-level values are set, by package, in the order it was made (ADR 0090).
fn package_scopes(session: &Session<'_>) -> Vec<PackageScope> {
    let mut packages: Vec<PackageScope> = Vec::new();
    for (id, declared) in session.made_since(0) {
        let Some(declared) = declared else { continue };
        let Some((path, name)) = declared.name.rsplit_once('.') else { continue };
        let declaration = (name.into(), id, declared.derived, declared.schema.clone(), declared.ty.clone());
        match packages.iter_mut().find(|package| package.path == path) {
            Some(package) => package.declared.push(declaration),
            None => packages.push(PackageScope { path: path.to_string(), declared: vec![declaration] }),
        }
    }
    packages
}

/// The index and value of a region's selection: the pair `(index, value)` the selector gives.
fn selection(pair: &Owned) -> (usize, Owned) {
    let mut items = pair.parts();
    assert_eq!(items.len(), 2, "a selector gives a pair");
    let value = items.pop().expect("the value of the pair");
    let index = items.pop().expect("the index of the pair");
    (index.words()[0] as usize, value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kachel_ir::{to_json_value, Clock, Fake, Runtime};
    use kachel_sema::{analyze, Arg};

    /// A `for` whose items change: the item with a kept key keeps its instance and its signal, and only the bindings that
    /// read a changed item run again (ADR 0028).
    const PROGRAM: &str = r#"fn label(v: int): string
  print("label")
  show(v)
end

component Host()
  state rows = [{id = 1, v = 10}, {id = 2, v = 20}]
  Column {
    for row in rows key row.id do
      Text { text = label(row.v) }
    end,
  }
end
"#;

    /// The cells of the items of the one `for` region of the tree, in order.
    fn item_cells(tree: &Tree) -> Vec<Option<NodeId>> {
        for entry in &tree.entries {
            if let Entry::Region { groups, .. } = entry {
                return groups.iter().map(|g| g.cell).collect();
            }
        }
        panic!("the tree has a for region");
    }

    #[test]
    fn a_changed_item_with_a_kept_key_keeps_its_instance() {
        let dir = std::env::temp_dir().join(format!("kachel-for-items-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("main.kl");
        std::fs::write(&file, PROGRAM).expect("the program is written");
        let analysis = analyze(&[Arg { display: "main.kl".into(), path: file }]).expect("the program is read");
        assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
        let program = kachel_ir::lower(&analysis);
        let host = program.components.iter().find(|c| c.name == "Host").expect("Host");
        let clock = Clock::Fake(Fake::new(0, 60_000, None));
        let mut out: Vec<u8> = Vec::new();
        let (before, after) = {
            let mut runtime = Runtime::new(&program, &mut out, clock).expect("a runtime");
            let mut tree = Tree::new(&mut runtime, &program);
            tree.build_root(host, Vec::new());
            let before = item_cells(&tree);
            tree.set_state("Host", "rows", r#"[{"id":1,"v":10},{"id":2,"v":99}]"#).expect("the state is set");
            (before, item_cells(&tree))
        };
        assert_eq!(before.len(), 2);
        assert_eq!(before, after, "both keys are kept, so both items keep their cells");
        // Two bindings ran when the tree was built; after the change only the binding of the changed item ran again.
        assert_eq!(String::from_utf8(out).expect("utf-8"), "label\nlabel\nlabel\n");
    }

    /// The same `for` with a tuple pattern, and with a record pattern: the names bind derived values of the item (ADR 0028,
    /// amendment), so the changed item runs its own binding only.
    const TUPLE_PROGRAM: &str = r#"fn label(v: int): string
  print("label")
  show(v)
end

component Host()
  state rows = [(1, 10), (2, 20)]
  Column {
    for (i, w) in rows key i do
      Text { text = label(w) }
    end,
  }
end
"#;

    const RECORD_PROGRAM: &str = r#"fn label(v: int): string
  print("label")
  show(v)
end

component Host()
  state rows = [{id = 1, v = 10}, {id = 2, v = 20}]
  Column {
    for {id, v} in rows key id do
      Text { text = label(v) }
    end,
  }
end
"#;

    /// A `Tally` keeps a `state` of its own; its `Host` lists one per item, with the item's value as its label.
    const TUPLE_TALLY_PROGRAM: &str = r#"component Tally({label = ""})
  state n = 0
  Column {
    Text { text = label },
    Text { text = "up", on_click = fn() n = n + 1 end },
  }
end

component Host()
  state rows = [(1, 10)]
  Column {
    for (i, w) in rows key i do
      Tally { label = show(w) }
    end,
  }
end
"#;

    const RECORD_TALLY_PROGRAM: &str = r#"component Tally({label = ""})
  state n = 0
  Column {
    Text { text = label },
    Text { text = "up", on_click = fn() n = n + 1 end },
  }
end

component Host()
  state rows = [{id = 1, v = 10}]
  Column {
    for {id, v} in rows key id do
      Tally { label = show(v) }
    end,
  }
end
"#;

    /// The program of `source`, checked and lowered; `name` gives its directory under the temporary directory.
    fn lowered(name: &str, source: &str) -> kachel_ir::Program {
        let dir = std::env::temp_dir().join(format!("kachel-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("main.kl");
        std::fs::write(&file, source).expect("the program is written");
        let analysis = analyze(&[Arg { display: "main.kl".into(), path: file }]).expect("the program is read");
        assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
        kachel_ir::lower(&analysis)
    }

    /// Builds `Host` of `program` on the interpreter, runs `steps` on its tree, and gives what `steps` gives with the
    /// output of the program.
    fn with_host<T>(program: &kachel_ir::Program, steps: impl FnOnce(&mut Tree) -> T) -> (T, String) {
        let host = program.components.iter().find(|c| c.name == "Host").expect("Host");
        let clock = Clock::Fake(Fake::new(0, 60_000, None));
        let mut out: Vec<u8> = Vec::new();
        let result = {
            let mut runtime = Runtime::new(program, &mut out, clock).expect("a runtime");
            let mut tree = Tree::new(&mut runtime, program);
            tree.build_root(host, Vec::new());
            steps(&mut tree)
        };
        (result, String::from_utf8(out).expect("utf-8"))
    }

    /// The `n` state of the instance at `path`, as JSON.
    fn state_n(tree: &Tree, path: &str) -> String {
        let (state, _) = tree.state_of(path).expect("the instance is at its path");
        let (_, n) = state.iter().find(|(name, _)| &**name == "n").expect("n is a state");
        to_json_value(n).to_string()
    }

    /// A `for` with destructured items, of which one changes: the item keeps its cell, and only its binding runs again.
    fn assert_changed_item_runs_its_bindings(source: &str, name: &str, rows_json: &str) {
        let program = lowered(name, source);
        let ((before, after), out) = with_host(&program, |tree| {
            let before = item_cells(tree);
            tree.set_state("Host", "rows", rows_json).expect("the state is set");
            (before, item_cells(tree))
        });
        assert_eq!(before.len(), 2);
        assert!(before.iter().all(Option::is_some), "each destructured item is a signal (ADR 0028, amendment)");
        assert_eq!(before, after, "both keys are kept, so both items keep their cells");
        assert_eq!(
            out, "label\nlabel\nlabel\n",
            "two bindings run when the tree is built, and after the change only the changed item's"
        );
    }

    #[test]
    fn a_changed_tuple_item_with_a_kept_key_runs_only_its_bindings() {
        assert_changed_item_runs_its_bindings(TUPLE_PROGRAM, "tuple-items", "[[1,10],[2,99]]");
    }

    #[test]
    fn a_changed_record_item_with_a_kept_key_runs_only_its_bindings() {
        assert_changed_item_runs_its_bindings(RECORD_PROGRAM, "record-items", r#"[{"id":1,"v":10},{"id":2,"v":99}]"#);
    }

    /// The log of made signals is empty after each settle: it would grow with each item that a running shell builds.
    #[test]
    fn a_settled_tree_keeps_no_log_of_the_signals_it_made() {
        let program = lowered("made-log", PROGRAM);
        let (marks, _) = with_host(&program, |tree| {
            let built = tree.session().made_mark();
            tree.set_state("Host", "rows", r#"[{"id":3,"v":1},{"id":4,"v":2}]"#).expect("the state is set");
            (built, tree.session().made_mark())
        });
        assert_eq!(marks, (0, 0));
    }

    /// A destructured item whose key is kept and value changed keeps its component and that component's `state`.
    fn assert_item_keeps_its_state(source: &str, name: &str, rows_json: &str) {
        let program = lowered(name, source);
        let ((before, after, rows), _) = with_host(&program, |tree| {
            tree.set_state("Host/Tally[1]", "n", "3").expect("the state is set");
            let before = state_n(tree, "Host/Tally[1]");
            tree.set_state("Host", "rows", rows_json).expect("the state is set");
            let (state, _) = tree.state_of("Host").expect("Host is at its path");
            let (_, rows) = state.iter().find(|(name, _)| &**name == "rows").expect("rows is a state");
            (before, state_n(tree, "Host/Tally[1]"), to_json_value(rows).to_string())
        });
        assert_eq!(before, "3");
        assert_eq!(after, "3", "the instance of the changed item is kept with its state");
        let expected: serde_json::Value = serde_json::from_str(rows_json).expect("the rows are JSON");
        assert_eq!(rows, expected.to_string(), "the item changed");
    }

    #[test]
    fn a_tuple_item_keeps_its_component_and_state_when_its_value_changes() {
        assert_item_keeps_its_state(TUPLE_TALLY_PROGRAM, "tuple-state", "[[1,99]]");
    }

    #[test]
    fn a_record_item_keeps_its_component_and_state_when_its_value_changes() {
        assert_item_keeps_its_state(RECORD_TALLY_PROGRAM, "record-state", r#"[{"id":1,"v":99}]"#);
    }

    /// A parent whose `Text` fails when `n` is 2, and whose child takes its prop `v` from `n` through `trace`, which prints.
    const FAILING_PROGRAM: &str = r#"fn trace(v: int): int
  print("trace")
  v
end

fn bad(v: int): string
  if v == 2 then panic("two") else show(v) end
end

component Child({v = 0})
  Text { text = show(v) }
end

component Host()
  state n = 0
  Column {
    Child { v = trace(n) },
    Text { text = bad(n) },
  }
end
"#;

    /// A writer that keeps what the program prints, readable while the runtime holds it.
    struct Shared(std::rc::Rc<std::cell::RefCell<Vec<u8>>>);

    impl std::io::Write for Shared {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.borrow_mut().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_failed_scope_releases_the_bindings_of_its_children() {
        let dir = std::env::temp_dir().join(format!("kachel-failed-scope-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("main.kl");
        std::fs::write(&file, FAILING_PROGRAM).expect("the program is written");
        let analysis = analyze(&[Arg { display: "main.kl".into(), path: file }]).expect("the program is read");
        assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
        let program = kachel_ir::lower(&analysis);
        let host = program.components.iter().find(|c| c.name == "Host").expect("Host");
        let clock = Clock::Fake(Fake::new(0, 60_000, None));
        let printed = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let mut sink = Shared(std::rc::Rc::clone(&printed));
        let mut runtime = Runtime::new(&program, &mut sink, clock).expect("a runtime");
        let mut tree = Tree::new(&mut runtime, &program);
        tree.build_root(host, Vec::new());
        tree.set_state("Host", "n", "2").expect("the state is set");
        assert_eq!(tree.panics.len(), 1, "the change makes the bar of Host fail");
        let before = printed.borrow().len();
        tree.set_state("Host", "n", "3").expect("the state is set again");
        assert_eq!(printed.borrow().len(), before, "the binding of the failed scope's child does not run again");
        assert_eq!(tree.panics.len(), 1, "no further panic");
    }

    /// A `for` whose group has two children: the first is built, the second fails when its prop is computed.
    const FAILING_GROUP_PROGRAM: &str = r#"fn boom(v: int): string
  if v == 2 then panic("boom") else show(v) end
end

component Good()
  Text { text = "good" }
end

component Host()
  Column {
    for n in [2] key n do
      Good {},
      Text { text = boom(n) },
    end,
  }
end
"#;

    #[test]
    fn a_group_whose_later_child_fails_destroys_the_children_it_built() {
        let dir = std::env::temp_dir().join(format!("kachel-failed-group-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("main.kl");
        std::fs::write(&file, FAILING_GROUP_PROGRAM).expect("the program is written");
        let analysis = analyze(&[Arg { display: "main.kl".into(), path: file }]).expect("the program is read");
        assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
        let program = kachel_ir::lower(&analysis);
        let host = program.components.iter().find(|c| c.name == "Host").expect("Host");
        let clock = Clock::Fake(Fake::new(0, 60_000, None));
        let mut out: Vec<u8> = Vec::new();
        let mut runtime = Runtime::new(&program, &mut out, clock).expect("a runtime");
        let mut tree = Tree::new(&mut runtime, &program);
        tree.build_root(host, Vec::new());
        assert_eq!(tree.panics.len(), 1, "the group fails once");
        let live = tree.scopes.iter().filter(|scope| scope.alive).count();
        assert_eq!(live, 1, "only Host is alive: the Good built before the failure is destroyed");
    }

    #[test]
    fn a_state_is_read_and_written_as_words_of_its_json_form() {
        // M3-07 (ADR 0036): `--state` and the inspector decode JSON into words of the state's type, and read them back as
        // the same JSON.
        let dir = std::env::temp_dir().join(format!("kachel-state-words-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory");
        let file = dir.join("main.kl");
        std::fs::write(&file, PROGRAM).expect("the program is written");
        let analysis = analyze(&[Arg { display: "main.kl".into(), path: file }]).expect("the program is read");
        assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
        let program = kachel_ir::lower(&analysis);
        let host = program.components.iter().find(|c| c.name == "Host").expect("Host");
        let clock = Clock::Fake(Fake::new(0, 60_000, None));
        let mut out: Vec<u8> = Vec::new();
        let mut runtime = Runtime::new(&program, &mut out, clock).expect("a runtime");
        let mut tree = Tree::new(&mut runtime, &program);
        tree.build_root(host, Vec::new());
        tree.set_state("Host", "rows", r#"[{"id":1,"v":10},{"id":2,"v":99}]"#).expect("the state is set");
        let (state, _) = tree.state_of("Host").expect("the instance is at its path");
        let (_, rows) = state.iter().find(|(name, _)| &**name == "rows").expect("rows is a state");
        assert_eq!(to_json_value(rows), serde_json::json!([{"id": 1, "v": 10}, {"id": 2, "v": 99}]));
    }

    /// The texts of a snapshot with the identity of their node, in paint order.
    fn texts(node: &Node, out: &mut Vec<(String, String)>) {
        if let Kind::Text { text } = &node.data.kind {
            out.push((text.clone(), node.ident.to_string()));
        }
        for child in &node.children {
            texts(child, out);
        }
    }

    /// The identities of the `Text` nodes of the tree (#112).
    fn text_idents(tree: &Tree) -> Vec<(String, String)> {
        let mut out = Vec::new();
        texts(&tree.snapshot().0, &mut out);
        out
    }

    /// The identity of the text `text` in a list of `texts`.
    fn ident_of(list: &[(String, String)], text: &str) -> String {
        list.iter().find(|(t, _)| t == text).map(|(_, ident)| ident.clone()).expect("the text is in the tree")
    }

    /// An `if` before a sibling, and a keyed `for` after it (#112).
    const IDENTITY_PROGRAM: &str = r#"component Host()
  state extra = false
  state items = [1, 2, 3]
  Column {
    if extra then Text { text = "extra" } end,
    Text { text = "sibling" },
    for n in items key n do
      Text { text = show(n) }
    end,
  }
end
"#;

    /// Toggling the `if` keeps the identity of the sibling, and reordering the keyed `for` keeps the identity of each item
    /// (#112): the identity of a region's node is its entry index, then the key and the index in the group.
    #[test]
    fn a_toggled_if_and_a_reordered_for_keep_the_identities_of_their_nodes() {
        let program = lowered("identities", IDENTITY_PROGRAM);
        let ((before, toggled, reordered), _) = with_host(&program, |tree| {
            let before = text_idents(tree);
            tree.set_state("Host", "extra", "true").expect("the state is set");
            let toggled = text_idents(tree);
            tree.set_state("Host", "items", "[3,1,2]").expect("the state is set");
            let reordered = text_idents(tree);
            (before, toggled, reordered)
        });
        assert_eq!(ident_of(&before, "sibling"), ident_of(&toggled, "sibling"), "the if keeps the sibling's identity");
        for text in ["1", "2", "3"] {
            assert_eq!(ident_of(&toggled, text), ident_of(&reordered, text), "a keyed item keeps its identity: {text}");
        }
        assert_ne!(ident_of(&before, "1"), ident_of(&before, "2"), "two items have two identities");
    }

    /// The program with one computed picture: `made` is a path that the program makes at run time (a variable).
    const COMPUTED: &str = r#"let made = "made.png"

component Host()
  Box { width = 10px, height = 10px, paint = [Image(made)] }
end
"#;

    /// A computed picture is loading when the tree first shows it, and ready once the loop has waited for its read: the
    /// loop does not go idle while the worker reads the file, and the settled tree shows the picture (#177).
    #[test]
    fn a_computed_image_is_loading_until_the_loop_has_waited_for_its_read() {
        let dir = std::env::temp_dir().join(format!("kachel-computed-image-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory");
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(&mut png, 1, 1);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().expect("header").write_image_data(&[1, 2, 3]).expect("data");
        std::fs::write(dir.join("made.png"), png).expect("the picture is written");
        let program = lowered("computed-image", COMPUTED);
        let image_of = |tree: &Tree| {
            let (_, facts) = tree.snapshot();
            facts.get("0/0").expect("the box has a fact").images.clone()
        };
        let ((first, settled), _) = with_host(&program, |tree| {
            let first = image_of(tree);
            tree.run_pending();
            (first, image_of(tree))
        });
        assert_eq!(first.len(), 1, "one picture");
        assert_eq!(first[0].key, kachel_image::Key::Path("made.png".into()));
        assert_eq!(first[0].state, kachel_image::State::Loading, "the first frame asks, and does not wait");
        assert_eq!(settled.len(), 1);
        assert!(
            matches!(&settled[0].state, kachel_image::State::Ready(_)),
            "the loop waited for the read: {:?}",
            settled[0].state
        );
    }

    /// The program that shows the computed picture while `shown` is true.
    const TOGGLED: &str = r#"let made = "made.png"

component Host()
  state shown = true
  Column {
    if shown then
      Box { id = "made", width = 10px, height = 10px, paint = [Image(made)] }
    end,
  }
end
"#;

    /// A picture that no element shows any more is freed by the settle that finds it so, and the program reads it again
    /// when an element shows it again: the loop waits for that read as it does for the first one (#177).
    #[test]
    fn a_picture_that_no_element_shows_is_freed_and_read_again_when_shown() {
        let dir = std::env::temp_dir().join(format!("kachel-toggled-image-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory");
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(&mut png, 1, 1);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().expect("header").write_image_data(&[1, 2, 3]).expect("data");
        std::fs::write(dir.join("made.png"), png).expect("the picture is written");
        let program = lowered("toggled-image", TOGGLED);
        let ((asked, shown, hidden, again), _) = with_host(&program, |tree| {
            // The first walk asks for the picture: it is loading until the loop has waited for the worker.
            let asked = state_of_made(tree);
            tree.run_pending();
            let shown = (tree.pictures_held(), state_of_made(tree));
            tree.set_state("Host", "shown", "false").expect("the state is set");
            tree.run_pending();
            let hidden = tree.pictures_held();
            tree.set_state("Host", "shown", "true").expect("the state is set");
            let _ = state_of_made(tree);
            tree.run_pending();
            (asked, shown, hidden, (tree.pictures_held(), state_of_made(tree)))
        });
        assert_eq!(asked, "Loading", "the first walk asks, and does not wait");
        assert_eq!(shown, (1, "Ready".to_string()), "the shown picture is read and ready");
        assert_eq!(hidden, 0, "the picture that nothing shows is freed");
        assert_eq!(again, (1, "Ready".to_string()), "shown again, it is read again and ready");
    }

    /// A8: a settle walks the elements to free the pictures only when a tree changed: settles with nothing changed do
    /// not walk, and a change walks again.
    #[test]
    fn a_settle_walks_the_elements_only_when_a_tree_changed() {
        let dir = std::env::temp_dir().join(format!("kachel-walks-image-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory");
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(&mut png, 1, 1);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().expect("header").write_image_data(&[1, 2, 3]).expect("data");
        std::fs::write(dir.join("made.png"), png).expect("the picture is written");
        let program = lowered("walks-image", TOGGLED);
        let ((idle, changed), _) = with_host(&program, |tree| {
            // The first walk asks for the picture, and the loop takes its result.
            let _ = state_of_made(tree);
            tree.run_pending();
            let before = tree.release_walks();
            tree.settle();
            tree.settle();
            tree.settle();
            let idle = tree.release_walks() - before;
            let before = tree.release_walks();
            tree.set_state("Host", "shown", "false").expect("the state is set");
            tree.run_pending();
            (idle, tree.release_walks() - before)
        });
        assert_eq!(idle, 0, "settles with nothing changed do not walk the elements");
        assert!(changed >= 1, "a change walks the elements again");
    }

    /// The state of the one picture that the nodes show, as the facts give it.
    fn state_of_made(tree: &Tree) -> String {
        let (_, facts) = tree.snapshot();
        let pictures = facts.pictures();
        assert_eq!(pictures.len(), 1, "one picture is shown");
        assert_eq!(pictures[0].key, kachel_image::Key::Path("made.png".into()));
        match &pictures[0].state {
            kachel_image::State::Ready(_) => "Ready".to_string(),
            kachel_image::State::Loading => "Loading".to_string(),
            kachel_image::State::Failed(reason) => format!("Failed: {reason}"),
        }
    }
}
