//! The render tree of one surface (ADR 0078): plain data between the program's tree and the renderer, with the layout, the
//! motion and the pointer state of the surface, and the walks that answer a pointer or a key with node paths. A node path
//! is the index path from the surface root (`0/2/1`). It holds no program value: the shell takes a handler from the facts.

use std::sync::Arc;

use kachel_render::{DrawList, FontSystem, Measure, Painter};

use crate::layout::{lay_out, layout, resolve, Laid, LayoutPass};
use crate::motion::Motion;
use crate::paint_nodes::paint;
use crate::style::{self, ModifierKind};
use crate::{Bounds, Kind, Node};

/// The render tree of one surface (ADR 0078): plain data between the program's tree and the renderer. It owns the
/// layout, the paint, the motion and the pointer state of the surface, and answers a pointer or a key with node
/// identities. It holds no program value. A bar, a popup and a panel each have a tree of their own.
pub(crate) struct RenderTree {
    /// The nodes as they were drawn last. `None` before the first frame.
    root: Option<Node>,
    /// The draw list of the last frame.
    list: Option<DrawList>,
    motion: Motion,
    pointer: Pointer,
    focus: Option<Arc<str>>,
    laid: Laid,
    pass: LayoutPass,
}

/// A frame that is laid out and painted, and waits for the backend (`RenderTree::show` after it was presented).
pub(crate) struct Drawn {
    pub(crate) node: Node,
    pub(crate) list: DrawList,
    /// The new layout, `None` when the last one was reused and still holds (ADR 0064).
    pub(crate) laid: Option<Laid>,
    pub(crate) pass: LayoutPass,
    /// The width, height and scale the frame was laid out and painted at.
    pub(crate) size: (f32, f32, f32),
}

impl RenderTree {
    /// The tree of a surface with no frame yet. `reduced` is Reduce Motion (#124).
    pub(crate) fn new(reduced: bool) -> RenderTree {
        RenderTree {
            root: None,
            list: None,
            motion: Motion::new(reduced),
            pointer: Pointer::default(),
            focus: None,
            laid: Laid::default(),
            pass: LayoutPass::Full,
        }
    }

    /// The tree of a popup or panel opened again after it was closed: its motion goes on, and it has no last tree
    /// (#125).
    pub(crate) fn reopened(self) -> RenderTree {
        RenderTree { motion: self.motion, ..RenderTree::new(false) }
    }

    /// The nodes drawn last, `None` before the first frame.
    pub(crate) fn root(&self) -> Option<&Node> {
        self.root.as_ref()
    }

    /// The draw list of the last frame, `None` before the first frame.
    pub(crate) fn list(&self) -> Option<&DrawList> {
        self.list.as_ref()
    }

    /// Whether the last layout was taffy's (`Full`) or the reuse of the one before (`Reused`, ADR 0064).
    pub(crate) fn pass(&self) -> LayoutPass {
        self.pass
    }

    /// The transitions of the surface (ADR 0067).
    pub(crate) fn motion(&self) -> &Motion {
        &self.motion
    }

    /// Whether a transition of the surface still runs.
    pub(crate) fn is_running(&self) -> bool {
        self.motion.is_running()
    }

    /// The layout of the last frame: its size and the boxes of its nodes (ADR 0064).
    pub(crate) fn laid(&self) -> &Laid {
        &self.laid
    }

    /// The pointer over the surface (SPEC 11.4).
    pub(crate) fn pointer(&self) -> &Pointer {
        &self.pointer
    }

    /// Sets the pointer over the surface.
    pub(crate) fn set_pointer(&mut self, pointer: Pointer) {
        self.pointer = pointer;
    }

    /// The identity of the focused node (#115), `None` for the surface root.
    pub(crate) fn focus(&self) -> Option<&Arc<str>> {
        self.focus.as_ref()
    }

    /// Sets the focused node (#115).
    pub(crate) fn set_focus(&mut self, focus: Option<Arc<str>>) {
        self.focus = focus;
    }

    /// Marks the pointer and the focus on a snapshot `node`, the paths of the pointer being those of the tree drawn
    /// last (#125).
    fn mark_snapshot(&self, node: &mut Node) {
        let pointer = match &self.root {
            Some(last) => follow(&self.pointer, last, node),
            None => self.pointer.clone(),
        };
        mark(node, "0", &pointer, self.focus.as_deref());
    }

    /// Marks, folds, steps the motion of, lays out and paints the snapshot `node` of a bar at `size` (width, height,
    /// scale) logical pixels, at the time `now`. None when the backend's surface is empty after scaling (E0029). The
    /// frame is not shown until `show` is called with it, after the backend took it.
    pub(crate) fn frame(
        &mut self,
        mut node: Node,
        size: (f32, f32, f32),
        now: i64,
        fonts: &mut FontSystem,
        measure: &mut Measure,
        background: [u8; 4],
    ) -> Option<Drawn> {
        let (width, height, scale) = size;
        self.mark_snapshot(&mut node);
        let (pass, laid) = layout(&mut node, size, fonts, measure, &self.laid, Some((&mut self.motion, now)));
        let mut painter = Painter::new(fonts, width as u32, height as u32, scale, background)?;
        paint(&node, &mut painter);
        let list = painter.finish();
        Some(Drawn { node, list, laid, pass, size })
    }

    /// The first half of a popup or a panel's frame (#125): its node is marked and folded, and its motion steps. A
    /// child that is leaving keeps the content it showed last, with the values of the ghost. Its size is taken after
    /// this (`finish_child`).
    pub(crate) fn begin_child(&mut self, mut node: Node, now: i64) -> Node {
        if let (true, Some(last)) = (node.exiting, &self.root) {
            let mut shown = last.clone();
            shown.folded = node.folded.take();
            shown.animations = std::mem::take(&mut node.animations);
            shown.exiting = true;
            return shown;
        }
        self.mark_snapshot(&mut node);
        resolve(&mut node, style::Inherit::default());
        self.motion.step(&mut node, now);
        node
    }

    /// The second half of a popup or a panel's frame, at its `size` (width, height, scale) (#125): laid out with the
    /// values its motion shows, and painted on a transparent surface. None when the surface is empty after scaling
    /// (E0029).
    pub(crate) fn finish_child(
        &mut self,
        mut node: Node,
        size: (f32, f32, f32),
        fonts: &mut FontSystem,
        measure: &mut Measure,
    ) -> Option<Drawn> {
        let (width, height, scale) = size;
        let (pass, laid) = lay_out(&mut node, size, fonts, measure, &self.laid);
        let mut painter = Painter::new(fonts, width as u32, height as u32, scale, [0, 0, 0, 0])?;
        paint(&node, &mut painter);
        let list = painter.finish();
        Some(Drawn { node, list, laid, pass, size })
    }

    /// Whether `drawn` shows what the surface shows: its list and size are those of the last frame and no motion runs
    /// (#128).
    pub(crate) fn unchanged(&self, drawn: &Drawn) -> bool {
        !self.motion.is_running() && self.laid.is_at(drawn.size) && self.list.as_ref() == Some(&drawn.list)
    }

    /// Records a frame that was shown, and moves the paths of the pointer to its tree (#125).
    pub(crate) fn show(&mut self, drawn: Drawn) {
        if let Some(last) = &self.root {
            self.pointer = follow(&self.pointer, last, &drawn.node);
        }
        self.root = Some(drawn.node);
        self.list = Some(drawn.list);
        if let Some(laid) = drawn.laid {
            self.laid = laid;
        }
        self.pass = drawn.pass;
    }
}

/// The node at an index path from the surface root: `0` is the root, `0/2/1` the first child of the third child of the
/// root's child 0 (the indices of the scene JSON, ADR 0031). None when the path is not a node of the tree.
pub(crate) fn node_at<'n>(root: &'n Node, path: &str) -> Option<&'n Node> {
    let mut parts = path.split('/');
    if parts.next() != Some("0") {
        return None;
    }
    parts.try_fold(root, |node, part| node.children.get(part.parse::<usize>().ok()?))
}

/// The pointer of a surface (SPEC 11.4, ADR 0033 point 5): its last position, the paths of the hovered nodes (the
/// topmost node under the pointer and its ancestors, from the root) and the path of the pressed node. The surface
/// session keeps it; program code cannot read it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Pointer {
    pub(crate) at: Option<(f32, f32)>,
    pub(crate) hovered: Vec<String>,
    pub(crate) pressed: Option<String>,
}

/// The topmost node at (x, y) that has an `on_click` handler, as its index path. Paint order is the tree's pre-order,
/// so the last match is the topmost one (ADR 0031). The handler is the program's: the caller takes it from the facts of
/// the node (#142).
pub(crate) fn hit(node: &Node, path: &str, x: f32, y: f32, found: &mut Option<String>) {
    if node.exiting || is_popup_below_root(node, path) {
        return;
    }
    if node.handlers.click && contains(node.painted, x, y) {
        *found = Some(path.to_string());
    }
    for (i, child) in node.children.iter().enumerate() {
        hit(child, &format!("{path}/{i}"), x, y, found);
    }
}

pub(crate) fn contains(b: Bounds, x: f32, y: f32) -> bool {
    x >= b.x && x < b.x + b.w && y >= b.y && y < b.y + b.h
}

/// Whether `node` at `path` is a popup or a panel inside its surface (#118, #120). It is out of its parent's flow and
/// gets no input there; the root of its own surface (path `0`) is an input node of that surface.
pub(crate) fn is_popup_below_root(node: &Node, path: &str) -> bool {
    path != "0" && node.kind.is_own_surface()
}

/// The topmost node at (x, y), of any kind, as its index path: the last one in paint order (pre-order), as `hit` walks.
pub(crate) fn topmost(node: &Node, path: &str, x: f32, y: f32, found: &mut Option<String>) {
    if node.exiting || is_popup_below_root(node, path) {
        return;
    }
    if contains(node.painted, x, y) {
        *found = Some(path.to_string());
    }
    for (i, child) in node.children.iter().enumerate() {
        topmost(child, &format!("{path}/{i}"), x, y, found);
    }
}

/// A node path and its ancestors, from the root: `0/1/2` gives `0`, `0/1` and `0/1/2`.
pub(crate) fn chain(path: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for (i, part) in path.split('/').enumerate() {
        if i > 0 {
            current.push('/');
        }
        current.push_str(part);
        out.push(current.clone());
    }
    out
}

/// The hovered paths at (x, y): the topmost node there and its ancestors, from the root (none outside the surface).
pub(crate) fn pointed_at(root: &Node, x: f32, y: f32) -> Vec<String> {
    let mut found = None;
    topmost(root, "0", x, y, &mut found);
    found.map_or_else(Vec::new, |path| chain(&path))
}

/// The node a press at (x, y) presses: the topmost node there that has a pressed modifier or a handler, searched from
/// it up through its ancestors (the first one found).
pub(crate) fn pressed_at(root: &Node, x: f32, y: f32) -> Option<String> {
    let mut found = None;
    topmost(root, "0", x, y, &mut found);
    chain(&found?).into_iter().rev().find(|path| {
        node_at(root, path)
            .is_some_and(|node| style::node_has_modifier(node, Some(ModifierKind::Pressed)) || node.handlers.click)
    })
}

pub(crate) fn has(paths: &[String], path: &str) -> bool {
    paths.iter().any(|p| p == path)
}

/// The pointer with its paths, which are paths of `old`, as paths of `new` (#125): a sibling that comes or leaves moves
/// the index of a node, and its identity stays. A node that is not in `new` is left out.
pub(crate) fn follow(pointer: &Pointer, old: &Node, new: &Node) -> Pointer {
    let moved = |path: &String| path_of(new, &node_at(old, path)?.ident, "0");
    Pointer {
        at: pointer.at,
        hovered: pointer.hovered.iter().filter_map(moved).collect(),
        pressed: pointer.pressed.as_ref().and_then(moved),
    }
}

/// The index path of the node with the identity `ident` in `node`, which is at `path`, and below.
pub(crate) fn path_of(node: &Node, ident: &str, path: &str) -> Option<String> {
    if &*node.ident == ident {
        return Some(path.to_string());
    }
    node.children.iter().enumerate().find_map(|(i, child)| path_of(child, ident, &format!("{path}/{i}")))
}

/// Sets the hovered, pressed and focused flags of a snapshot from the pointer and the focus of its surface, before
/// layout reads them.
pub(crate) fn mark(node: &mut Node, path: &str, pointer: &Pointer, focus: Option<&str>) {
    node.hovered = has(&pointer.hovered, path);
    node.pressed = pointer.pressed.as_deref() == Some(path);
    node.focused = focus == Some(&*node.ident);
    for (i, child) in node.children.iter_mut().enumerate() {
        mark(child, &format!("{path}/{i}"), pointer, focus);
    }
}

/// The focus a click at `path` sets (#115): the identity of the nearest ancestor-or-self of that node with `on_key`, or
/// None (the surface root).
pub(crate) fn focus_from(root: &Node, path: &str) -> Option<Arc<str>> {
    chain(path).into_iter().rev().find_map(|p| {
        node_at(root, &p).filter(|node| !node.exiting && node.handlers.key).map(|node| node.ident.clone())
    })
}

/// The focus a click at (x, y) sets (#115): from the topmost node there. None outside the surface.
pub(crate) fn focus_at(root: &Node, x: f32, y: f32) -> Option<Arc<str>> {
    let mut found = None;
    topmost(root, "0", x, y, &mut found);
    found.and_then(|path| focus_from(root, &path))
}

/// The path of the surface's root element (#115): the root node, or below it the first node that is not a component. A
/// component is a wrapper, with no element of its own, so a key with no focus starts at the element the bar draws
/// first.
pub(crate) fn root_element(root: &Node) -> String {
    let mut path = "0".to_string();
    let mut node = root;
    while let (Kind::Component { .. }, Some(first)) = (&node.kind, node.children.first()) {
        node = first;
        path.push_str("/0");
    }
    path
}

/// The index path of the node with the identity `ident`, if it is in the tree and not leaving (#115).
pub(crate) fn path_of_ident(node: &Node, path: &str, ident: &str) -> Option<String> {
    if node.exiting || is_popup_below_root(node, path) {
        return None;
    }
    if &*node.ident == ident {
        return Some(path.to_string());
    }
    node.children.iter().enumerate().find_map(|(i, child)| path_of_ident(child, &format!("{path}/{i}"), ident))
}

/// Whether a change from `before` to `after` restyles the nodes: a node whose hovered or pressed state changes and
/// whose style has a modifier (a node without one looks the same). A change that restyles nothing schedules no frame.
pub(crate) fn restyles(node: &Node, path: &str, before: &Pointer, after: &Pointer) -> bool {
    let hover_changed = has(&before.hovered, path) != has(&after.hovered, path);
    let press_changed = (before.pressed.as_deref() == Some(path)) != (after.pressed.as_deref() == Some(path));
    if (hover_changed || press_changed) && style::node_has_modifier(node, None) {
        return true;
    }
    node.children.iter().enumerate().any(|(i, child)| restyles(child, &format!("{path}/{i}"), before, after))
}
