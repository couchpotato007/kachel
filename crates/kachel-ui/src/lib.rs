//! The element tree of a shell (SPEC 10.1, 10.4, ADR 0022, ADR 0023). An element description from the interpreter becomes an
//! instance tree (`Builder`): components run their bodies, built-ins become nodes. A component that panics while it is
//! built is replaced by an error node. Taffy lays the tree out in logical pixels (`layout`), the painter draws it
//! (`paint`), and `scene` describes it as JSON.

use std::borrow::Cow;
use std::rc::Rc;

use kachel_ir::{text_of, to_json_value, Component, ElementKind, Owned, Panic, Program, Runtime, Ty};
use kachel_render::{font_system, FontSystem, Measure, Painter};
use serde_json::{json, Map, Value as Json};
use style::{Computed, Place, State};
use taffy::prelude::*;
use taffy::Position as TaffyPosition;

pub use inspect::{base64, default_socket, socket_dir, unbase64, Inspector};
pub use reload::{CarriedState, CarriedSurface, Carry, Check, QUIET_MS};
pub use shell::{
    BackendEvent, Headless, NoDisplay, PointerAction, PopupDesc, Shell, SurfaceBackend, SurfaceDesc, SurfaceId,
    SurfaceView,
};
pub use tree::{StateError, Tree};

mod frame_log;
mod inspect;
mod motion;
pub use motion::reduced_from_env;
mod paint;
use paint::PaintItem;
mod positioner;
mod reload;
mod shell;
mod style;
mod tree;

/// A component instance: its id (unique within one tree, the root is 0), its name, its path (`Counter/Row[1]`, SPEC 10.2),
/// and the values of its `state` and `derived` declarations by name.
#[derive(Debug, Clone)]
pub struct Scope {
    pub id: usize,
    pub component: String,
    pub path: String,
    pub state: Vec<(Rc<str>, Owned)>,
    pub derived: Vec<(Rc<str>, Owned)>,
}

/// How the children of a flex container line up across its cross axis (`items`, the `style` utilities `items_*`), and how
/// one child lines up on its own (`align_self`, the `self_*` utilities; `Stretch` is only written there).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
    Stretch,
}

/// Where a popup sits next to its parent element (#118, `Placement` of the prelude): below, above, left or right of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    Below,
    Above,
    Left,
    Right,
}

/// Where a panel sits on its output (#120, `Position` of the prelude): one of nine places.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Position {
    TopLeft,
    TopCenter,
    TopRight,
    MiddleLeft,
    Middle,
    MiddleRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

/// How a panel takes the keyboard (#120, `Keyboard` of the prelude).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keyboard {
    Never,
    OnDemand,
    Exclusive,
}

/// What a node of the instance tree is. The look of an element is its `style` (ADR 0033), not a field here.
#[derive(Debug, Clone)]
pub enum Kind {
    /// `Text`: one line of text.
    Text { text: String },
    /// `Row`: children in a row.
    Row,
    /// `Column`: children in a column.
    Column,
    /// `Box`: children in a column.
    Box,
    /// `Button`: a label. It has no look of its own: `active` is semantic, and a style that depends on it is a reactive
    /// `style` list. It has no children.
    Button { text: String, active: bool },
    /// `Popup` (#118): anchored to its parent element, with its children as its content. `offset` is in logical pixels.
    Popup { placement: Placement, align: Align, offset: f32 },
    /// `Panel` (#120): a surface of its own, placed on its output. `margin` is the gap to the anchored edges and
    /// `exclusive_zone` the space it reserves, in logical pixels.
    Panel { position: Position, margin: f32, keyboard: Keyboard, exclusive_zone: f32 },
    /// A component instance. Its only child is the element the component returned.
    Component { scope: Scope },
    /// A component that panicked while it was built: its subtree is replaced by this node (ADR 0009 point 5, ADR 0023).
    Error { component: String, code: &'static str, message: String, at: String },
}

impl Kind {
    /// Whether the node is drawn on a surface of its own, out of its parent's flow (#118, #120): a popup or a panel. Such a
    /// node takes no room in its parent, gets no input there and is painted on its own surface.
    pub(crate) fn is_own_surface(&self) -> bool {
        matches!(self, Kind::Popup { .. } | Kind::Panel { .. })
    }
}

/// A rectangle in logical pixels, relative to the surface.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Bounds {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// A node of the instance tree. `props` are the props of the element, by label, read when the tree is snapshot; `deps`
/// lists, for each bound prop, the names of the signals it reads now (the bindings of the scene, ADR 0024); `bounds` is
/// set by `layout`.
#[derive(Debug, Clone)]
pub struct Node {
    pub kind: Kind,
    pub props: Vec<(Rc<str>, Owned)>,
    pub deps: Vec<(Rc<str>, Vec<String>)>,
    pub children: Vec<Node>,
    pub bounds: Bounds,
    /// The box the node paints and hit-tests in: `bounds` under the transforms of the node and its ancestors (#111). Set
    /// by `layout` (`set_painted`); equal to `bounds` for an untransformed node.
    pub(crate) painted: Bounds,
    /// The product of the scales of the node and its ancestors: the factor of its radius, borders and text size on paint.
    pub(crate) paint_scale: f32,
    /// The pointer is over the node or a node below it (SPEC 11.4), set by the surface before `layout`.
    pub(crate) hovered: bool,
    /// The node is pressed by the pointer (SPEC 11.4), set by the surface before `layout`.
    pub(crate) pressed: bool,
    /// The node is the focused node of its surface (#115): the last click that reached a node with `on_key` set it.
    /// Set by `mark`, before `layout`.
    pub(crate) focused: bool,
    /// The paint stack of the node, from its `paint` prop, painted from the first to the last in its box (M6, ADR 0076).
    pub(crate) paint: Vec<PaintItem>,
    /// The folded style, with the values inherited from the parent (set by `layout`; `None` for a component and an error).
    pub(crate) folded: Option<style::Folded>,
    /// The transitions running on the node in this frame (ADR 0067), set by `Motion::step`. Empty when none runs.
    pub(crate) animations: Vec<motion::Animation>,
    /// The identity of the node, stable across the frames of a surface (#112, ADR 0069): the identity of its parent, `/`,
    /// and its segment (its index among the entries of its parent, or `[key]` and its index for a node of a region). The
    /// root is `0`. Motion keys its state by it, where a path would shift when a sibling is toggled.
    pub(crate) ident: Rc<str>,
    /// The node is leaving (#112, ADR 0069): a ghost of an `exiting` modifier. It takes space in the layout, and it gets no
    /// pointer input (`hit` and `topmost` skip it and its subtree).
    pub(crate) exiting: bool,
    /// The paint stack the motion shows while a stack runs (M6-07): its layers with their alphas; `None` paints the node's own
    /// stack.
    pub(crate) paint_shown: Option<Vec<(PaintItem, f32)>>,
    /// The run of the paint stack, as the scene shows it (M6-07): its mode, progress and driver kind. `None` when no run runs.
    pub(crate) paint_run: Option<motion::PaintRun>,
}

/// The text and size of an error node (ADR 0023): the component and the code, in white on a red background.
const ERROR_TEXT_SIZE: f32 = 12.0;
const ERROR_BACKGROUND: [u8; 4] = [0xbf, 0x61, 0x6a, 0xff];
const WHITE: [u8; 4] = [0xff, 0xff, 0xff, 0xff];

/// The labels of the props that `builtin_kind` reads per element. The test checks each one against the element props
/// table (`kachel_sema::elements`), so a label read here that the table lacks fails the suite. Test-only: `builtin_kind`
/// spells the labels out, because its `Kind` fields are typed.
#[cfg(test)]
const TEXT_LABELS: &[&str] = &["text"];
#[cfg(test)]
const BUTTON_LABELS: &[&str] = &["text", "active"];
#[cfg(test)]
const PANEL_LABELS: &[&str] = &["position", "margin", "keyboard", "exclusive_zone"];

/// The kind of a built-in element with its props (SPEC 10.1). Sema gives every prop a value: the defaults are in the
/// lowered element. A component is not built-in.
fn builtin_kind(kind: ElementKind, props: &[(Rc<str>, Owned)]) -> Kind {
    match kind {
        ElementKind::Text => Kind::Text { text: text_prop(props, "text") },
        ElementKind::Row => Kind::Row,
        ElementKind::Column => Kind::Column,
        ElementKind::Box => Kind::Box,
        ElementKind::Button => Kind::Button { text: text_prop(props, "text"), active: bool_prop(props, "active") },
        ElementKind::Popup => Kind::Popup {
            placement: placement_prop(props),
            align: align_prop(props),
            offset: opt_length(props, "offset").unwrap_or(0.0),
        },
        ElementKind::Panel => Kind::Panel {
            position: position_prop(props),
            margin: opt_length(props, "margin").unwrap_or(0.0),
            keyboard: keyboard_prop(props),
            exclusive_zone: opt_length(props, "exclusive_zone").unwrap_or(0.0),
        },
        ElementKind::Component(_) | ElementKind::ComponentInstance { .. } => {
            unreachable!("a component is built by its instance")
        }
    }
}

pub(crate) fn prop<'v>(props: &'v [(Rc<str>, Owned)], label: &str) -> Option<&'v Owned> {
    props.iter().find(|(l, _)| &**l == label).map(|(_, v)| v)
}

/// A `Length` prop in logical pixels, if the element has it.
pub(crate) fn opt_length(props: &[(Rc<str>, Owned)], label: &str) -> Option<f32> {
    match prop(props, label).map(|value| (value.info().ty(), value.words()[0])) {
        Some((Ty::Length, bits)) => Some(f64::from_bits(bits) as f32),
        _ => None,
    }
}

fn text_prop(props: &[(Rc<str>, Owned)], label: &str) -> String {
    prop(props, label).and_then(text_of).map_or_else(String::new, str::to_string)
}

/// The `placement` prop of a `Popup`: the tag of the prelude's `Placement` (`Below` is 0). Sema gives every prop a value.
fn placement_prop(props: &[(Rc<str>, Owned)]) -> Placement {
    match prop(props, "placement").map(Owned::tag) {
        Some(1) => Placement::Above,
        Some(2) => Placement::Left,
        Some(3) => Placement::Right,
        _ => Placement::Below,
    }
}

/// The `align` prop of a `Popup`: the tag of the prelude's `Align` (`Start` is 0, `Center` 1, `End` 2).
/// `Stretch` and `Between` place a popup at the `Center`, as the default.
fn align_prop(props: &[(Rc<str>, Owned)]) -> Align {
    match prop(props, "align").map(Owned::tag) {
        Some(0) => Align::Start,
        Some(2) => Align::End,
        _ => Align::Center,
    }
}

/// The `position` prop of a `Panel`: the tag of the prelude's `Position` (`TopLeft` is 0, in declaration order).
fn position_prop(props: &[(Rc<str>, Owned)]) -> Position {
    match prop(props, "position").map(Owned::tag) {
        Some(0) => Position::TopLeft,
        Some(2) => Position::TopRight,
        Some(3) => Position::MiddleLeft,
        Some(4) => Position::Middle,
        Some(5) => Position::MiddleRight,
        Some(6) => Position::BottomLeft,
        Some(7) => Position::BottomCenter,
        Some(8) => Position::BottomRight,
        _ => Position::TopCenter,
    }
}

/// The `keyboard` prop of a `Panel`: the tag of the prelude's `Keyboard` (`Never` is 0, `OnDemand` 1, `Exclusive` 2).
fn keyboard_prop(props: &[(Rc<str>, Owned)]) -> Keyboard {
    match prop(props, "keyboard").map(Owned::tag) {
        Some(0) => Keyboard::Never,
        Some(2) => Keyboard::Exclusive,
        _ => Keyboard::OnDemand,
    }
}

pub(crate) fn bool_prop(props: &[(Rc<str>, Owned)], label: &str) -> bool {
    matches!(prop(props, label), Some(value) if matches!(value.info().ty(), Ty::Bool) && value.words()[0] != 0)
}

/// The props of a component instance: one value per prop, sorted by label, as the props record of the component is. A
/// prop left out takes its default, which is a call of the default function in the instance (ADR 0023).
/// Whether `layout` ran taffy (`Full`) or copied the bounds of the previous layout (`Reused`, ADR 0064).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutPass {
    Full,
    Reused,
}

impl LayoutPass {
    /// The name of the pass in the scene and the inspector: `full` or `reused`.
    pub fn name(self) -> &'static str {
        match self {
            LayoutPass::Full => "full",
            LayoutPass::Reused => "reused",
        }
    }
}

/// Lays `root` out on a surface of `width` x `height` logical pixels (taffy's flexbox, ADR 0018). The root fills the
/// surface in each dimension where it does not set its own size. A `Text` is measured first and has that size as its
/// leaf size, unless it sets one.
///
/// `previous` is the laid-out tree of the last frame of the same surface, at the same size and scale (the caller checks
/// that, as the surface size is not in the tree). If it has the same shape as `root` and every node has the same layout
/// values (`Computed::layout_eq`, ADR 0064), its bounds are copied and taffy does not run (`Reused`). Otherwise taffy lays
/// the tree out (`Full`).
///
/// `motion` is the motion of the surface and the frame time (ADR 0067): it runs after `resolve` and before the reuse check,
/// so that the values it shows are the ones laid out.
pub fn layout(
    root: &mut Node,
    width: f32,
    height: f32,
    fs: &mut FontSystem,
    measure: &mut Measure,
    previous: Option<&Node>,
    motion: Option<(&mut motion::Motion, i64)>,
) -> LayoutPass {
    resolve(root, style::Inherit::default());
    // The motion runs before the layout (ADR 0068): an animated length is the shown one when the layout reads it.
    if let Some((motion, now)) = motion {
        motion.step(root, now);
    }
    lay_out(root, width, height, fs, measure, previous)
}

/// `layout` of a tree whose styles are folded and whose motion has run: the values its nodes show are the ones laid out. The
/// popups and panels use it, as their size depends on those values (#125).
pub(crate) fn lay_out(
    root: &mut Node,
    width: f32,
    height: f32,
    fs: &mut FontSystem,
    measure: &mut Measure,
    previous: Option<&Node>,
) -> LayoutPass {
    if let Some(previous) = previous {
        if same_layout(root, previous) {
            copy_bounds(root, previous);
            set_painted(root, (1.0, 0.0, 0.0));
            return LayoutPass::Reused;
        }
    }
    let mut tree: TaffyTree<()> = TaffyTree::new();
    let top = add(root, &mut tree, fs, measure, (width, height), true);
    let surface = tree
        .new_with_children(
            Style {
                size: Size { width: length(width), height: length(height) },
                align_items: AlignItems::START,
                ..Default::default()
            },
            &[top],
        )
        .expect("taffy root");
    tree.compute_layout(
        surface,
        Size { width: AvailableSpace::Definite(width), height: AvailableSpace::Definite(height) },
    )
    .expect("taffy layout");
    place(root, &tree, top, (0.0, 0.0), true);
    set_painted(root, (1.0, 0.0, 0.0));
    LayoutPass::Full
}

/// Sets the painted box and the paint scale of every node, top-down (#111, paint-only transforms). A node scales about the
/// centre of its layout box and then translates; its children paint under its transform. `parent` is the scale and the
/// offset of the parent's transform, `p' = scale * p + offset`, so a child's offset is `parent.scale * local + parent.offset`.
/// An untransformed node (scale 1, no translate) has its layout box exactly.
fn set_painted(node: &mut Node, parent: (f32, f32, f32)) {
    let (parent_scale, parent_x, parent_y) = parent;
    let (scale, tx, ty) = match &node.folded {
        Some(folded) => (folded.computed.scale, folded.computed.translate[0], folded.computed.translate[1]),
        None => (1.0, 0.0, 0.0),
    };
    let b = node.bounds;
    let (cx, cy) = (b.x + b.w / 2.0, b.y + b.h / 2.0);
    let local_x = cx * (1.0 - scale) + tx;
    let local_y = cy * (1.0 - scale) + ty;
    let scale_here = parent_scale * scale;
    let x = parent_scale * local_x + parent_x;
    let y = parent_scale * local_y + parent_y;
    node.painted =
        Bounds { x: scale_here * b.x + x, y: scale_here * b.y + y, w: scale_here * b.w, h: scale_here * b.h };
    node.paint_scale = scale_here;
    for child in &mut node.children {
        set_painted(child, (scale_here, x, y));
    }
}

/// Whether `node` lays out as `old` does (ADR 0064): the same kind per node, the same text of a `Text` and a `Button`, the
/// same error of an error node, the same number of children, the same layout values of every built-in node, recursively.
/// A component has no style of its own: it compares by kind and children.
fn same_layout(node: &Node, old: &Node) -> bool {
    let same_kind = match (&node.kind, &old.kind) {
        (Kind::Text { text: a }, Kind::Text { text: b }) => a == b,
        (Kind::Button { text: a, .. }, Kind::Button { text: b, .. }) => a == b,
        (Kind::Component { .. }, Kind::Component { .. }) => true,
        (Kind::Error { component: a, code: x, .. }, Kind::Error { component: b, code: y, .. }) => a == b && x == y,
        (Kind::Row, Kind::Row) | (Kind::Column, Kind::Column) | (Kind::Box, Kind::Box) => true,
        (Kind::Popup { .. }, Kind::Popup { .. }) => true,
        (Kind::Panel { .. }, Kind::Panel { .. }) => true,
        _ => false,
    };
    let same_style = match (&node.folded, &old.folded) {
        (Some(a), Some(b)) => a.computed.layout_eq(&b.computed),
        (None, None) => true,
        _ => false,
    };
    same_kind
        && same_style
        && node.children.len() == old.children.len()
        && node.children.iter().zip(&old.children).all(|(n, o)| same_layout(n, o))
}

/// Sets the bounds of every node of `node` to the bounds of the same node of `old`, which has the same shape (`same_layout`).
fn copy_bounds(node: &mut Node, old: &Node) {
    node.bounds = old.bounds;
    for (child, old_child) in node.children.iter_mut().zip(&old.children) {
        copy_bounds(child, old_child);
    }
}

/// The size of a node: its computed size if the element sets it, else the root's surface size (`fill`) for a root, else
/// the size of its content (`content`), else automatic.
fn dimension(size: Option<f32>, fill: Option<f32>, content: Option<f32>) -> Dimension {
    match size.or(fill).or(content) {
        Some(x) => length(x),
        None => auto(),
    }
}

/// The computed values of a built-in node (ADR 0033): none for a component or an error node.
fn computed(node: &Node) -> Computed {
    node.folded.as_ref().map_or(style::NONE, |folded| folded.computed)
}

/// Folds the style of every node top-down (ADR 0033, point 8): a built-in element takes the values its parent passes on,
/// and a component passes the values of its parent on to its element.
fn resolve(node: &mut Node, parent: style::Inherit) {
    if matches!(node.kind, Kind::Component { .. } | Kind::Error { .. }) {
        node.folded = None;
        for child in &mut node.children {
            resolve(child, parent);
        }
        return;
    }
    let folded = style::of(node, parent).expect("a built-in element has a style");
    let inherit = folded.inherit;
    node.folded = Some(folded);
    for child in &mut node.children {
        resolve(child, inherit);
    }
}

/// The taffy border of the computed border widths `[top, right, bottom, left]`.
fn border_rect(b: [f32; 4]) -> taffy::Rect<LengthPercentage> {
    taffy::Rect { top: length(b[0]), right: length(b[1]), bottom: length(b[2]), left: length(b[3]) }
}

/// The taffy margin of the computed margin, as `[top, right, bottom, left]`.
fn margin_rect(m: [f32; 4]) -> taffy::Rect<LengthPercentageAuto> {
    taffy::Rect { top: length(m[0]), right: length(m[1]), bottom: length(m[2]), left: length(m[3]) }
}

/// The size of a content box with the computed padding and border around it.
fn padded(content: (f32, f32), c: &Computed) -> (f32, f32) {
    (
        content.0 + c.padding[1] + c.padding[3] + c.border[1] + c.border[3],
        content.1 + c.padding[0] + c.padding[2] + c.border[0] + c.border[2],
    )
}

/// The minimum and maximum sizes of the computed values, as taffy's `min_size` and `max_size` (automatic where unset).
fn bounds(c: &Computed) -> (Size<LengthPercentageAuto>, Size<LengthPercentageAuto>) {
    let bound = |x: Option<f32>| match x {
        Some(x) => length(x),
        None => auto(),
    };
    (
        Size { width: bound(c.min_width), height: bound(c.min_height) },
        Size { width: bound(c.max_width), height: bound(c.max_height) },
    )
}

/// The style of a leaf: its size is its content (`content`), or the surface for a root; `c` is its computed values.
fn leaf_style(c: &Computed, root: bool, surface: (f32, f32), content: (f32, f32)) -> Style {
    let (min_size, max_size) = bounds(c);
    Style {
        size: Size {
            width: dimension(c.width, root.then_some(surface.0), Some(content.0)),
            height: dimension(c.height, root.then_some(surface.1), Some(content.1)),
        },
        min_size,
        max_size,
        margin: margin_rect(c.margin),
        border: border_rect(c.border),
        align_self: c.align_self.map(taffy_self),
        flex_grow: c.grow,
        flex_shrink: c.shrink,
        ..Default::default()
    }
}

/// The taffy alignment of a cross-axis alignment: the `items` of a container (M4).
fn taffy_align(align: Align) -> AlignItems {
    match align {
        Align::Start => AlignItems::START,
        Align::Center => AlignItems::CENTER,
        Align::End => AlignItems::END,
        Align::Stretch => AlignItems::STRETCH,
    }
}

/// The taffy `align_self` of a child (`self_*`, M5-07): the same alignments as `items`, with `FlexStart` and `FlexEnd`
/// for the two ends.
fn taffy_self(align: Align) -> AlignSelf {
    match align {
        Align::Start => AlignSelf::FLEX_START,
        Align::Center => AlignSelf::CENTER,
        Align::End => AlignSelf::FLEX_END,
        Align::Stretch => AlignSelf::STRETCH,
    }
}

/// The taffy node of `node`: a component has the node of its element, so it has none of its own. `root` is true for the
/// top node of the tree, which takes the surface size where it sets none.
fn add(
    node: &Node,
    tree: &mut TaffyTree<()>,
    fs: &mut FontSystem,
    measure: &mut Measure,
    surface: (f32, f32),
    root: bool,
) -> NodeId {
    match &node.kind {
        Kind::Component { .. } => add(&node.children[0], tree, fs, measure, surface, root),
        Kind::Text { text, .. } => {
            let c = computed(node);
            let content = padded(measure.text_size(fs, text, c.text_size, c.font_weight), &c);
            tree.new_leaf(leaf_style(&c, root, surface, content)).expect("taffy leaf")
        }
        Kind::Button { text, .. } => {
            let c = computed(node);
            let content = padded(measure.text_size(fs, text, c.text_size, c.font_weight), &c);
            tree.new_leaf(leaf_style(&c, root, surface, content)).expect("taffy leaf")
        }
        Kind::Error { component, code, .. } => {
            let content = measure.text_size(fs, &error_text(component, code), ERROR_TEXT_SIZE, 400);
            tree.new_leaf(leaf_style(&style::NONE, root, surface, content)).expect("taffy leaf")
        }
        Kind::Row => {
            let style = container(&computed(node), FlexDirection::Row, root, surface);
            add_children(node, style, tree, fs, measure, surface)
        }
        Kind::Column => {
            let style = container(&computed(node), FlexDirection::Column, root, surface);
            add_children(node, style, tree, fs, measure, surface)
        }
        // A popup or a panel takes no room in its parent (#118, #120): inside a surface it is out of the flow, with no taffy
        // children. Its content is laid out on its own surface, where it is the root.
        Kind::Popup { .. } | Kind::Panel { .. } if !root => {
            tree.new_leaf(Style { display: Display::None, ..Default::default() }).expect("taffy leaf")
        }
        Kind::Box | Kind::Popup { .. } | Kind::Panel { .. } => {
            let style = container(&computed(node), FlexDirection::Column, root, surface);
            let children: Vec<NodeId> =
                node.children.iter().map(|c| add(c, tree, fs, measure, surface, false)).collect();
            // A placed child of a box is out of the flow (M6-02): taffy takes it out, and `place` sets its bounds.
            if matches!(node.kind, Kind::Box) {
                for (child, &id) in node.children.iter().zip(&children) {
                    if placement(child).is_some() {
                        let mut child_style = tree.style(id).expect("taffy style").clone();
                        child_style.position = TaffyPosition::Absolute;
                        tree.set_style(id, child_style).expect("taffy style");
                    }
                }
            }
            tree.new_with_children(style, &children).expect("taffy container")
        }
    }
}

/// The place and the offset of a child of a `Box`, when it is placed out of the flow (M6-02). A component is placed by its
/// element.
fn placement(node: &Node) -> Option<(Place, [f32; 2])> {
    match node.kind {
        Kind::Component { .. } => placement(&node.children[0]),
        _ => {
            let c = computed(node);
            c.place.map(|place| (place, c.offset))
        }
    }
}

/// The absolute origin of a child of size `size` placed at `place` in the content box `content`, moved by `offset` (M6-02):
/// the place is a corner, an edge's middle or the centre; `offset` moves it right and down.
fn placed_origin(place: Place, content: Bounds, size: (f32, f32), offset: [f32; 2]) -> (f32, f32) {
    let (w, h) = size;
    let x = match place {
        Place::TopLeft | Place::MiddleLeft | Place::BottomLeft => content.x,
        Place::TopCenter | Place::Middle | Place::BottomCenter => content.x + (content.w - w) / 2.0,
        Place::TopRight | Place::MiddleRight | Place::BottomRight => content.x + content.w - w,
    };
    let y = match place {
        Place::TopLeft | Place::TopCenter | Place::TopRight => content.y,
        Place::MiddleLeft | Place::Middle | Place::MiddleRight => content.y + (content.h - h) / 2.0,
        Place::BottomLeft | Place::BottomCenter | Place::BottomRight => content.y + content.h - h,
    };
    (x + offset[0], y + offset[1])
}

/// Whether a popup or a panel has the size it had when `old` was laid out (#126): the same layout values and content, and the
/// same explicit size, so `popup_size` would give the same answer.
pub(crate) fn same_popup_size(node: &Node, old: &Node) -> bool {
    let explicit = |node: &Node| (opt_length(&node.props, "width"), opt_length(&node.props, "height"));
    explicit(node) == explicit(old) && same_layout(node, old)
}

/// The size a popup takes at its largest (#118): its node laid out at max-content, with its `width` and `height` props
/// when they are set. Its children are laid out as the children of a column, and its nested popups are out of the flow.
pub(crate) fn popup_size(node: &Node, fs: &mut FontSystem, measure: &mut Measure) -> (f32, f32) {
    let mut tree: TaffyTree<()> = TaffyTree::new();
    let style = container(&computed(node), FlexDirection::Column, false, (0.0, 0.0));
    let children: Vec<NodeId> =
        node.children.iter().map(|c| add(c, &mut tree, fs, measure, (0.0, 0.0), false)).collect();
    let top = tree.new_with_children(style, &children).expect("taffy container");
    tree.compute_layout(top, Size { width: AvailableSpace::MaxContent, height: AvailableSpace::MaxContent })
        .expect("taffy layout");
    let size = tree.layout(top).expect("taffy layout").size;
    let width = opt_length(&node.props, "width").unwrap_or(size.width);
    let height = opt_length(&node.props, "height").unwrap_or(size.height);
    (width.ceil(), height.ceil())
}

/// The taffy node of a flex container with the children of `node`.
fn add_children(
    node: &Node,
    style: Style,
    tree: &mut TaffyTree<()>,
    fs: &mut FontSystem,
    measure: &mut Measure,
    surface: (f32, f32),
) -> NodeId {
    let children: Vec<NodeId> = node.children.iter().map(|c| add(c, tree, fs, measure, surface, false)).collect();
    tree.new_with_children(style, &children).expect("taffy container")
}

/// The style of a flex container: its direction, the computed `gap` along the main axis, the computed padding and margin,
/// `justify` along the main axis and `items` across it, its flex factors and its sizes.
fn container(c: &Computed, direction: FlexDirection, root: bool, surface: (f32, f32)) -> Style {
    let cross = taffy_align(c.items);
    let main = match c.justify {
        style::Justify::Start => JustifyContent::START,
        style::Justify::Center => JustifyContent::CENTER,
        style::Justify::End => JustifyContent::END,
        style::Justify::Between => JustifyContent::SPACE_BETWEEN,
    };
    // The gap along the main axis. With `flex_wrap` the gap between the lines (the cross axis) is the same; without it the
    // cross gap stays 0, so a container that does not wrap lays out as before (M5-07).
    let gap = match (direction, c.wrap) {
        (FlexDirection::Row, false) => Size { width: length(c.gap), height: length(0.0) },
        (FlexDirection::Row, true) => Size { width: length(c.gap), height: length(c.gap) },
        (_, false) => Size { width: length(0.0), height: length(c.gap) },
        (_, true) => Size { width: length(c.gap), height: length(c.gap) },
    };
    let (flex_wrap, align_content) =
        if c.wrap { (FlexWrap::Wrap, AlignContent::START) } else { (FlexWrap::NoWrap, AlignContent::NORMAL) };
    let pad = c.padding;
    let (min_size, max_size) = bounds(c);
    Style {
        flex_direction: direction,
        flex_wrap,
        align_content,
        align_items: cross,
        align_self: c.align_self.map(taffy_self),
        justify_content: main,
        gap,
        padding: taffy::Rect {
            top: length(pad[0]),
            right: length(pad[1]),
            bottom: length(pad[2]),
            left: length(pad[3]),
        },
        margin: margin_rect(c.margin),
        border: border_rect(c.border),
        size: Size {
            width: dimension(c.width, root.then_some(surface.0), None),
            height: dimension(c.height, root.then_some(surface.1), None),
        },
        min_size,
        max_size,
        flex_grow: c.grow,
        flex_shrink: c.shrink,
        ..Default::default()
    }
}

/// The line an error node shows: the component and the code of its panic.
fn error_text(component: &str, code: &str) -> String {
    format!("{component}: {code}")
}

/// Sets the bounds of `node`, whose taffy node is `id`, given the absolute origin of its parent's box.
///
/// `top` is true for the root of a surface: a popup there is the root of its own surface, and it is placed like a box. A
/// popup below the root is out of the flow (#118): no bounds, and its children are not placed here.
fn place(node: &mut Node, tree: &TaffyTree<()>, id: NodeId, parent: (f32, f32), top: bool) {
    let layout = tree.layout(id).expect("taffy layout of a node");
    let x = parent.0 + layout.location.x;
    let y = parent.1 + layout.location.y;
    match node.kind {
        Kind::Component { .. } => {
            place(&mut node.children[0], tree, id, parent, top);
            node.bounds = node.children[0].bounds;
        }
        Kind::Popup { .. } | Kind::Panel { .. } if !top => node.bounds = Bounds::default(),
        _ => {
            node.bounds = Bounds { x, y, w: layout.size.width, h: layout.size.height };
            let c = computed(node);
            // The content box of a box: inside its border and padding. A placed child is put in it (M6-02).
            let content = Bounds {
                x: x + c.border[3] + c.padding[3],
                y: y + c.border[0] + c.padding[0],
                w: layout.size.width - c.border[1] - c.border[3] - c.padding[1] - c.padding[3],
                h: layout.size.height - c.border[0] - c.border[2] - c.padding[0] - c.padding[2],
            };
            let is_box = matches!(node.kind, Kind::Box);
            let child_ids = tree.children(id).expect("taffy children");
            for (child, child_id) in node.children.iter_mut().zip(child_ids) {
                match placement(child) {
                    Some((place_at, offset)) if is_box => {
                        let size = tree.layout(child_id).expect("taffy layout").size;
                        let loc = tree.layout(child_id).expect("taffy layout").location;
                        let (ox, oy) = placed_origin(place_at, content, (size.width, size.height), offset);
                        // `place` adds taffy's location to the origin it is given, so the origin is passed less it.
                        place(child, tree, child_id, (ox - loc.x, oy - loc.y), false);
                    }
                    _ => place(child, tree, child_id, (x, y), false),
                }
            }
        }
    }
}

/// Paints the tree in order (SPEC 10.5): every built-in element fills its computed background (`bg`) and draws its border,
/// with corners of its radius. A text draws its line at its bounds in its font size and weight, a button centres its label,
/// and an error node shows its line on the red background. The opacity of an element multiplies the alpha of everything it
/// paints and of its children (ADR 0033).
pub fn paint(node: &Node, painter: &mut Painter) {
    // The root of a popup or panel surface is painted itself; the popups and panels below it are on their own surfaces
    // (#118, #120).
    if node.kind.is_own_surface() {
        let c = computed(node);
        paint_box(node, painter, &c, c.opacity);
        for child in &node.children {
            paint_at(child, painter, c.opacity);
        }
    } else {
        paint_at(node, painter, 1.0);
    }
}

/// `paint` with the product of the opacities of the ancestors (`opacity`), the node's own included once it is applied.
fn paint_at(node: &Node, painter: &mut Painter, opacity: f32) {
    // A popup or a panel below a surface root is painted on its own surface, not in its parent (#118, #120).
    if node.kind.is_own_surface() {
        return;
    }
    let c = computed(node);
    let opacity = opacity * c.opacity;
    let b = node.painted;
    let s = node.paint_scale;
    match &node.kind {
        Kind::Text { text, .. } => {
            paint_box(node, painter, &c, opacity);
            // The line starts in the content box: inside the border and the padding (left and top).
            let (x, y) = (b.x + (c.border[3] + c.padding[3]) * s, b.y + (c.border[0] + c.padding[0]) * s);
            painter.text(text, x, y, c.text_size * s, c.font_weight, scaled(c.color, opacity));
        }
        Kind::Box | Kind::Row | Kind::Column => paint_box(node, painter, &c, opacity),
        Kind::Button { text, .. } => {
            paint_box(node, painter, &c, opacity);
            centred_text(painter, b, text, c.text_size * s, c.font_weight, scaled(c.color, opacity));
        }
        Kind::Error { component, code, .. } => {
            painter.rect(b.x, b.y, b.w, b.h, 0.0, scaled(ERROR_BACKGROUND, opacity));
            centred_text(painter, b, &error_text(component, code), ERROR_TEXT_SIZE * s, 400, scaled(WHITE, opacity));
        }
        // A popup returned above: it is painted on its own surface.
        Kind::Component { .. } | Kind::Popup { .. } | Kind::Panel { .. } => {}
    }
    for child in &node.children {
        paint_at(child, painter, opacity);
    }
}

/// The paint stack of `node` in its state (M6, ADR 0076): with a `hover` or `pressed` block, the paint of the props its
/// active blocks lay over its own, else the stack it was built with.
pub(crate) fn paint_of(node: &Node) -> Cow<'_, [PaintItem]> {
    if !node.props.iter().any(|(label, _)| &**label == "hover" || &**label == "pressed") {
        return Cow::Borrowed(&node.paint);
    }
    let state = State { hovered: node.hovered, pressed: node.pressed, ..State::default() };
    Cow::Owned(paint::of_props(&style::effective_props(&node.props, state)))
}

/// Paints the box of `node`: its shadows, then its background (a linear gradient replaces the colour), then its paint stack
/// (M6, ADR 0076), drawn in order from the first paint to the last, then its border (ADR 0070). A shadow is drawn outside
/// the box. The shadows are drawn last layer first, so the first layer is on top, as in CSS. A transparent background
/// is not filled.
fn paint_box(node: &Node, painter: &mut Painter, c: &Computed, opacity: f32) {
    let b = node.painted;
    let s = node.paint_scale;
    let rect = [b.x, b.y, b.w, b.h];
    if let Some(shadow) = c.shadow {
        for layer in shadow.list().iter().rev() {
            let offset = [layer.x * s, layer.y * s];
            painter.shadow(rect, c.radius * s, offset, layer.blur * s, layer.spread * s, scaled(layer.color, opacity));
        }
    }
    if let Some(gradient) = c.gradient {
        let mut stops = vec![(0.0, scaled(gradient.from, opacity))];
        if let Some(via) = gradient.via {
            stops.push((0.5, scaled(via, opacity)));
        }
        stops.push((1.0, scaled(gradient.to, opacity)));
        painter.gradient(rect, c.radius * s, gradient.direction, &stops);
    } else if c.background[3] > 0 {
        painter.rect(b.x, b.y, b.w, b.h, c.radius * s, scaled(c.background, opacity));
    }
    // A stack that runs (M6-07) is drawn as the motion shows it, each layer with its alpha; else the stack of the node.
    let own = paint_of(node);
    let layers: Vec<(&PaintItem, f32)> = match &node.paint_shown {
        Some(shown) => shown.iter().map(|(item, alpha)| (item, *alpha)).collect(),
        None => own.iter().map(|item| (item, 1.0)).collect(),
    };
    for (item, alpha) in layers {
        let opacity = opacity * alpha;
        match item {
            PaintItem::Fill(color) => painter.rect(b.x, b.y, b.w, b.h, c.radius * s, scaled(*color, opacity)),
            PaintItem::Gradient { direction, stops } => match stops.as_slice() {
                [] => {}
                [only] => painter.rect(b.x, b.y, b.w, b.h, c.radius * s, scaled(*only, opacity)),
                _ => {
                    let last = (stops.len() - 1) as f32;
                    let stops: Vec<(f32, [u8; 4])> =
                        stops.iter().enumerate().map(|(i, color)| (i as f32 / last, scaled(*color, opacity))).collect();
                    painter.gradient(rect, c.radius * s, *direction, &stops);
                }
            },
            PaintItem::Border { widths, color } => {
                if widths.iter().any(|width| *width > 0.0) {
                    painter.border(rect, c.radius * s, widths.map(|width| width * s), scaled(*color, opacity));
                }
            }
            PaintItem::Shadow { x, y, blur, spread, color } => {
                painter.shadow(rect, c.radius * s, [x * s, y * s], blur * s, spread * s, scaled(*color, opacity));
            }
        }
    }
    draw_border(node, painter, c, opacity);
}

/// Draws the border of `node` where a width is set: the color is the text color unless `border_color` sets one.
fn draw_border(node: &Node, painter: &mut Painter, c: &Computed, opacity: f32) {
    if c.border.iter().any(|width| *width > 0.0) {
        let b = node.painted;
        let s = node.paint_scale;
        let color = c.border_color.unwrap_or(c.color);
        let widths = c.border.map(|width| width * s);
        painter.border([b.x, b.y, b.w, b.h], c.radius * s, widths, scaled(color, opacity));
    }
}

/// A color with its alpha multiplied by `opacity`.
fn scaled(color: [u8; 4], opacity: f32) -> [u8; 4] {
    let [r, g, b, a] = color;
    [r, g, b, (f32::from(a) * opacity).round() as u8]
}

/// Draws `text` centred in the box `b`, at a font size and weight.
fn centred_text(painter: &mut Painter, b: Bounds, text: &str, size: f32, weight: i64, color: [u8; 4]) {
    let (w, h) = painter.measure(text, size, weight);
    painter.text(text, b.x + (b.w - w) / 2.0, b.y + (b.h - h) / 2.0, size, weight, color);
}

/// Puts `"reduced_motion": true` at the top of a scene when Reduce Motion is on (#124). The key is absent when it is off, so
/// the scenes of the other runs do not change.
pub(crate) fn mark_reduced_motion(scene: &mut Json, reduced: bool) {
    if let (true, Json::Object(map)) = (reduced, scene) {
        map.insert("reduced_motion".into(), json!(true));
    }
}

/// The scene JSON of a laid-out tree (ADR 0022): the surface size and scale, and the nodes with their type, bounds and
/// props (as the std/json mapping writes them).
pub fn scene(root: &Node, width: u32, height: u32, scale: f32) -> Json {
    json!({
        "size": {"w": width, "h": height},
        "scale": scale,
        "root": node_json(root),
    })
}

/// The `id` prop of a built-in element (#121): the string the program gave it, or `None` when it has none. A component's
/// own props are not ids, so a component node has none.
pub(crate) fn node_id(node: &Node) -> Option<String> {
    if matches!(node.kind, Kind::Component { .. }) {
        return None;
    }
    let (_, value) = node.props.iter().find(|(label, _)| &**label == "id")?;
    match to_json_value(value) {
        Json::String(id) => Some(id),
        _ => None,
    }
}

/// The ids that more than one node of a surface's tree has (W0015, #121), each with the paths of its nodes in tree order.
/// Ids are listed in the order of their first node. An exiting node and its subtree are left out: an element that leaves
/// while its successor with the same id enters is no mistake. A tree without ids allocates nothing, and paths are built
/// only for the ids that are duplicates.
pub(crate) fn duplicate_ids(root: &Node) -> Vec<(String, Vec<String>)> {
    /// The child indices of a node below the root (the root's path is empty).
    fn collect(node: &Node, indices: &mut Vec<usize>, found: &mut Vec<(String, Vec<Vec<usize>>)>) {
        if node.exiting {
            return;
        }
        if let Some(id) = node_id(node) {
            match found.iter_mut().find(|(known, _)| *known == id) {
                Some((_, paths)) => paths.push(indices.clone()),
                None => found.push((id, vec![indices.clone()])),
            }
        }
        for (i, child) in node.children.iter().enumerate() {
            indices.push(i);
            collect(child, indices, found);
            indices.pop();
        }
    }
    /// Whether a node that is not exiting, or one below it, has an id. Checks the props only, so it allocates nothing.
    fn has_id(node: &Node) -> bool {
        !node.exiting
            && ((!matches!(node.kind, Kind::Component { .. }) && node.props.iter().any(|(label, _)| &**label == "id"))
                || node.children.iter().any(has_id))
    }
    if !has_id(root) {
        return Vec::new();
    }
    let mut found = Vec::new();
    collect(root, &mut Vec::new(), &mut found);
    found
        .into_iter()
        .filter(|(_, paths)| paths.len() > 1)
        .map(|(id, paths)| {
            let texts =
                paths.iter().map(|indices| indices.iter().fold("0".to_string(), |p, i| format!("{p}/{i}"))).collect();
            (id, texts)
        })
        .collect()
}

/// The type of a node as the scene writes it (`type`), and whether it is a component (`component`).
pub(crate) fn kind_of(node: &Node) -> (String, bool) {
    match &node.kind {
        Kind::Text { .. } => ("Text".to_string(), false),
        Kind::Row => ("Row".to_string(), false),
        Kind::Column => ("Column".to_string(), false),
        Kind::Box => ("Box".to_string(), false),
        Kind::Popup { .. } => ("Popup".to_string(), false),
        Kind::Panel { .. } => ("Panel".to_string(), false),
        Kind::Button { .. } => ("Button".to_string(), false),
        Kind::Component { scope } => (scope.component.clone(), true),
        Kind::Error { .. } => ("Error".to_string(), false),
    }
}

/// The `text` prop of a node, as the scene shows it (`find text=`, #121), or `None` when it has none.
pub(crate) fn node_text(node: &Node) -> Option<String> {
    let (_, value) = node.props.iter().find(|(label, _)| &**label == "text")?;
    match to_json_value(value) {
        Json::String(text) => Some(text),
        _ => None,
    }
}

fn node_json(node: &Node) -> Json {
    let (kind, component) = kind_of(node);
    let mut props = Map::new();
    match &node.kind {
        Kind::Error { component, code, message, at } => {
            props.insert("component".into(), json!(component));
            props.insert("code".into(), json!(code));
            props.insert("message".into(), json!(message));
            props.insert("at".into(), json!(at));
        }
        _ => {
            // `style` is shown as the node's `style` and `computed` (ADR 0033), not as a prop. A `$` prop is an animation
            // binding of the site (`$spring:`, `$tween:`, ADR 0068), read by the UI, not a prop of the element.
            // `id` (#121) is shown as the node's own `id`, not as a prop. An empty `paint` (M6, ADR 0076) is the default, which
            // is left out as the default `style` is, so the scenes of the programs that do not paint stay the same. The
            // `hover`, `pressed`, `starting` and `exiting` blocks (M6, ADR 0076; #139) are shown under `modifiers`.
            let has_id = node_id(node).is_some();
            for (label, value) in node.props.iter().filter(|(label, value)| {
                let default_paint =
                    &**label == "paint" && matches!(value.info().ty(), Ty::Array(_)) && value.array_len() == 0;
                let block = matches!(&**label, "hover" | "pressed" | "starting" | "exiting");
                &**label != "style"
                    && !label.starts_with('$')
                    && !(has_id && &**label == "id")
                    && !default_paint
                    && !block
            }) {
                props.insert(label.to_string(), scene_value(value));
            }
        }
    }
    let bounds = node.bounds;
    let children: Vec<Json> = node.children.iter().map(node_json).collect();
    let bindings: Map<String, Json> =
        node.deps.iter().map(|(label, names)| (label.to_string(), json!(names))).collect();
    let mut out = json!({
        "type": kind,
        "component": component,
        "bounds": {"x": bounds.x, "y": bounds.y, "w": bounds.w, "h": bounds.h},
        "props": Json::Object(props),
        "children": children,
        "bindings": Json::Object(bindings),
        "hovered": node.hovered,
        "pressed": node.pressed,
    });
    // A `starting` block is active while a run of kind `starting` runs on the node, an `exiting` block on a ghost (#139).
    let starting = node.animations.iter().any(|a| a.kind == "starting");
    let modifiers: Vec<Json> =
        [("hover", node.hovered), ("pressed", node.pressed), ("starting", starting), ("exiting", node.exiting)]
            .into_iter()
            .filter_map(|(kind, active)| {
                let (_, block) = node.props.iter().find(|(label, _)| &**label == kind)?;
                Some(json!({"kind": kind, "active": active, "props": scene_value(block)}))
            })
            .collect();
    if !modifiers.is_empty() {
        out["modifiers"] = Json::Array(modifiers);
    }
    if node.painted != bounds {
        let painted = node.painted;
        out["painted"] = json!({"x": painted.x, "y": painted.y, "w": painted.w, "h": painted.h});
    }
    if let Kind::Component { scope } = &node.kind {
        let object = out.as_object_mut().expect("the node is an object");
        object.insert("path".into(), json!(scope.path));
        object.insert("state".into(), named_values(&scope.state));
        object.insert("derived".into(), named_values(&scope.derived));
    }
    if let Some(folded) = &node.folded {
        let object = out.as_object_mut().expect("the node is an object");
        let utilities: Vec<Json> = folded.entries.iter().map(entry_json).collect();
        object.insert("style".into(), Json::Array(utilities));
        object.insert("computed".into(), computed_json(&node.kind, &folded.computed, &folded.inherited));
    }
    if let Some(id) = node_id(node) {
        out["id"] = json!(id);
    }
    if node.focused {
        let object = out.as_object_mut().expect("the node is an object");
        object.insert("focused".into(), json!(true));
    }
    if node.exiting {
        let object = out.as_object_mut().expect("the node is an object");
        object.insert("exiting".into(), json!(true));
    }
    if let Some(shown) = &node.paint_shown {
        let object = out.as_object_mut().expect("the node is an object");
        let layers: Vec<Json> =
            shown.iter().map(|(item, alpha)| json!({"layer": paint::layer_json(item), "alpha": alpha})).collect();
        object.insert("paint_shown".into(), Json::Array(layers));
    }
    if let Some(run) = &node.paint_run {
        let object = out.as_object_mut().expect("the node is an object");
        object.insert("paint_run".into(), json!({"mode": run.mode, "progress": run.progress, "kind": run.kind}));
    }
    if !node.animations.is_empty() {
        let animations: Vec<Json> = node
            .animations
            .iter()
            .map(|a| {
                json!({"property": a.property, "from": a.from.text(a.field), "to": a.to.text(a.field), "progress": a.progress, "kind": a.kind})
            })
            .collect();
        let object = out.as_object_mut().expect("the node is an object");
        object.insert("animations".into(), Json::Array(animations));
    }
    out
}

/// One entry of a `style` list as the scene shows it (ADR 0062, ADR 0033 point 5): a utility with its written form, or a
/// modifier with whether it applies and its own entries.
fn entry_json(entry: &style::Entry) -> Json {
    match entry.active {
        None => json!({"utility": entry.written, "overridden": entry.overridden}),
        Some(active) => json!({
            "utility": entry.written,
            "active": active,
            "styles": entry.styles.iter().map(entry_json).collect::<Vec<Json>>(),
            "overridden": entry.overridden,
        }),
    }
}

/// The name of a place as the scene shows it, in snake case.
fn place_name(place: Place) -> &'static str {
    match place {
        Place::TopLeft => "top_left",
        Place::TopCenter => "top_center",
        Place::TopRight => "top_right",
        Place::MiddleLeft => "middle_left",
        Place::Middle => "middle",
        Place::MiddleRight => "middle_right",
        Place::BottomLeft => "bottom_left",
        Place::BottomCenter => "bottom_center",
        Place::BottomRight => "bottom_right",
    }
}

/// The computed values as the scene shows them (ADR 0033): padding and margin as `[top, right, bottom, left]`, the
/// background always, the flex factors, the sizes that are set, the `direction`, `gap`, `justify` and `items` of a flex
/// container (`Row`, `Column`, `Box`) and the `color` of a text or a button.
fn computed_json(kind: &Kind, c: &Computed, inherited: &[&str]) -> Json {
    let mut out = Map::new();
    out.insert("padding".into(), json!(c.padding));
    out.insert("margin".into(), json!(c.margin));
    if let Some(place) = c.place {
        out.insert("place".into(), json!(place_name(place)));
        out.insert("offset".into(), json!(c.offset));
    }
    let direction = match kind {
        Kind::Row => Some("row"),
        Kind::Column | Kind::Box | Kind::Popup { .. } | Kind::Panel { .. } => Some("column"),
        _ => None,
    };
    if direction.is_some() {
        out.insert("gap".into(), json!(c.gap));
    }
    out.insert("background".into(), json!(style::hex(c.background)));
    out.insert("border".into(), json!(c.border));
    out.insert("border_color".into(), json!(style::hex(c.border_color.unwrap_or(c.color))));
    out.insert("radius".into(), json!(c.radius));
    out.insert("text_size".into(), json!(c.text_size));
    out.insert("font_weight".into(), json!(c.font_weight));
    out.insert("opacity".into(), json!(c.opacity));
    if c.translate != [0.0; 2] {
        out.insert("translate".into(), json!([format!("{}px", c.translate[0]), format!("{}px", c.translate[1])]));
    }
    if c.scale != 1.0 {
        out.insert("scale".into(), json!(c.scale));
    }
    if c.transition.groups != 0 {
        let groups: Vec<&str> = [(1, "colors"), (2, "opacity"), (4, "shadow"), (8, "transform"), (16, "layout")]
            .into_iter()
            .filter(|(bit, _)| c.transition.groups & bit != 0)
            .map(|(_, name)| name)
            .collect();
        let duration = format!("{}ms", c.transition.duration_ms);
        let mut transition = json!({"groups": groups, "duration": duration, "easing": c.transition.easing.name()});
        if c.transition.delay_ms != 0 {
            transition["delay"] = json!(format!("{}ms", c.transition.delay_ms));
        }
        out.insert("transition".into(), transition);
    }
    if let Some(shadow) = c.shadow {
        let layers: Vec<Json> = shadow
            .list()
            .iter()
            .map(|layer| {
                json!({
                    "x": format!("{}px", layer.x),
                    "y": format!("{}px", layer.y),
                    "blur": format!("{}px", layer.blur),
                    "spread": format!("{}px", layer.spread),
                    "color": style::hex(layer.color),
                })
            })
            .collect();
        out.insert("shadow".into(), json!(layers));
    }
    if let Some(gradient) = c.gradient {
        let mut value = json!({
            "direction": style::direction_name(gradient.direction),
            "from": style::hex(gradient.from),
            "to": style::hex(gradient.to),
        });
        if let Some(via) = gradient.via {
            value["via"] = json!(style::hex(via));
        }
        out.insert("gradient".into(), value);
    }
    if let Some(align) = c.align_self {
        out.insert("align_self".into(), json!(items_name(align)));
    }
    out.insert("inherited".into(), json!(inherited));
    out.insert("grow".into(), json!(c.grow));
    out.insert("shrink".into(), json!(c.shrink));
    if let Some(direction) = direction {
        out.insert("direction".into(), json!(direction));
        out.insert("justify".into(), json!(justify_name(c.justify)));
        out.insert("items".into(), json!(items_name(c.items)));
        if c.wrap {
            out.insert("wrap".into(), json!(true));
        }
    }
    for (label, size) in [
        ("width", c.width),
        ("height", c.height),
        ("min_width", c.min_width),
        ("min_height", c.min_height),
        ("max_width", c.max_width),
        ("max_height", c.max_height),
    ] {
        if let Some(size) = size {
            out.insert(label.into(), json!(size));
        }
    }
    if matches!(kind, Kind::Text { .. } | Kind::Button { .. }) {
        out.insert("color".into(), json!(style::hex(c.color)));
    }
    Json::Object(out)
}

/// The written name of a main-axis alignment in the scene.
fn justify_name(justify: style::Justify) -> &'static str {
    match justify {
        style::Justify::Start => "start",
        style::Justify::Center => "center",
        style::Justify::End => "end",
        style::Justify::Between => "between",
    }
}

/// The written name of a cross-axis alignment in the scene.
fn items_name(items: Align) -> &'static str {
    match items {
        Align::Start => "start",
        Align::Center => "center",
        Align::End => "end",
        Align::Stretch => "stretch",
    }
}

/// The values of named signals (`state`, `derived`) as the scene shows them.
fn named_values(values: &[(Rc<str>, Owned)]) -> Json {
    Json::Object(values.iter().map(|(name, value)| (name.to_string(), scene_value(value))).collect())
}

/// A prop as the scene shows it: its std/json value, or `true` for a function (an `on_click` that is set, ADR 0023).
fn scene_value(value: &Owned) -> Json {
    if matches!(value.info().ty(), Ty::Fn(..)) {
        return Json::Bool(true);
    }
    // A value that reaches a closure or a regex has no JSON form: it is shown by its type, not encoded (the encoder
    // would stop the shell).
    let reach = kachel_ir::reach(value.info().ty());
    if reach.closure || reach.regex {
        return Json::String(format!("<{}>", value.info().ty()));
    }
    to_json_value(value)
}

/// The result of rendering one component: the PNG bytes, the scene JSON, and the panics that replaced a component by an
/// error node (the program still rendered, ADR 0023).
pub struct Rendered {
    pub png: Vec<u8>,
    pub scene: Json,
    pub panics: Vec<Panic>,
}

/// A `--state` value to set before the render (SPEC 10.2): the path of the instance, the name of the state, and the JSON.
#[derive(Debug, Clone)]
pub struct StateInput {
    pub path: String,
    pub name: String,
    pub json: String,
}

/// Why a render stopped: the program's own initialisation panicked, or a `--state` value could not be set.
#[derive(Debug)]
pub enum RenderError {
    Panic(Panic),
    State(StateError),
    /// The GPU could not draw the list (E0028), or cannot draw this frame (E0029).
    Renderer(kachel_render::RenderError),
    /// The clock cannot be moved: `--at` and `--settle` need a fake clock (E0014).
    Clock(String),
    /// The animations did not settle within 60 s of fake time (E0032).
    Settle,
}

/// How a render looks and runs: the scale and background of the surface, the time it is rendered at (`at`, the fake time
/// after the start, ADR 0067) and whether the transitions are run until they settle (`settle`). Without `at` nor `settle`
/// the render is the snapshot of the tree as it is. The runtime (the clock, the fake niri service, the evaluator) is given
/// to `render` separately (ADR 0049).
pub struct Options {
    pub scale: f32,
    pub background: [u8; 4],
    pub at: Option<i64>,
    pub settle: bool,
    /// Reduce Motion (#124): the motion jumps as a shell's does, and the scene says so.
    pub reduced: bool,
}

/// Renders `component` with the props given (`None` for a prop left out, which takes its default) and the `states` set
/// in order, on a surface of `width` x `height` logical pixels, with `options`. The runtime is built by `runtime` from the
/// program, so that the caller chooses the evaluator and its output (ADR 0049). A panic of the program's own initialisation
/// is returned as it is; a panic inside a component is reported in `Rendered::panics`. `instance` is the instance of
/// `component` of a monomorphized program (70-D), `None` on the interpreter.
#[allow(clippy::too_many_arguments)]
pub fn render<'a>(
    program: &'a Program,
    component: &Component,
    instance: Option<usize>,
    given: Vec<(Rc<str>, Option<Owned>)>,
    states: &[StateInput],
    (width, height): (u32, u32),
    options: Options,
    runtime: impl FnOnce(&'a Program) -> Result<Runtime<'a>, Panic>,
) -> Result<Rendered, RenderError> {
    let Options { scale, background, at, settle, reduced } = options;
    let mut runtime = runtime(program).map_err(RenderError::Panic)?;
    let mut tree = Tree::new(&mut runtime, program);
    tree.build_root_as(component, instance, given);
    for input in states {
        tree.set_state(&input.path, &input.name, &input.json).map_err(RenderError::State)?;
    }
    let mut panics = Vec::new();
    let mut fs = font_system();
    let mut measure = Measure::default();
    let mut root;
    if at.is_some() || settle {
        let mut motion = motion::Motion::new(reduced);
        let size = (width, height);
        let end = tree.runtime().now_ms() + at.unwrap_or(0);
        // The first frame is the start: its values are first sights, which animate nothing.
        frame_at(&mut tree, &mut motion, &mut fs, &mut measure, size, &mut panics);
        // The frames of the timers due before `end`, each at its own time.
        while let Some(due) = tree.runtime().next_due().filter(|due| *due <= end) {
            advance_to(&mut tree, due, &mut panics)?;
            frame_at(&mut tree, &mut motion, &mut fs, &mut measure, size, &mut panics);
        }
        advance_to(&mut tree, end, &mut panics)?;
        root = frame_at(&mut tree, &mut motion, &mut fs, &mut measure, size, &mut panics);
        // `settle`: frames of `FRAME_MS` until no transition runs, or E0032 after `SETTLE_LIMIT_MS`.
        while settle && motion.is_running() {
            if tree.runtime().now_ms() - end >= SETTLE_LIMIT_MS {
                return Err(RenderError::Settle);
            }
            let next = tree.runtime().now_ms() + motion::FRAME_MS;
            advance_to(&mut tree, next, &mut panics)?;
            root = frame_at(&mut tree, &mut motion, &mut fs, &mut measure, size, &mut panics);
        }
    } else {
        root = tree.snapshot();
        layout(&mut root, width as f32, height as f32, &mut fs, &mut measure, None, None);
    }
    panics.splice(0..0, std::mem::take(&mut tree.panics));
    let Some(mut painter) = Painter::new(&mut fs, width, height, scale, background) else {
        return Err(RenderError::Renderer(kachel_render::RenderError::EmptyFrame { width, height, scale }));
    };
    paint(&root, &mut painter);
    let frame = kachel_render::render(&painter.finish(), &mut fs).map_err(RenderError::Renderer)?;
    let png = frame.encode_png().expect("a PNG of the surface");
    let mut scene = scene(&root, width, height, scale);
    mark_reduced_motion(&mut scene, reduced);
    Ok(Rendered { png, scene, panics })
}

/// The time a render's motion is settled to, after which E0032 is reported (ADR 0067), in ms of fake time.
const SETTLE_LIMIT_MS: i64 = 60_000;

/// The frame of a render at the clock's time: the tree settled and snapshotted, laid out, and its transitions stepped to
/// the time (ADR 0067). The panics of the callbacks that ran are kept in `panics`.
fn frame_at(
    tree: &mut Tree<'_, '_>,
    motion: &mut motion::Motion,
    fs: &mut FontSystem,
    measure: &mut Measure,
    (width, height): (u32, u32),
    panics: &mut Vec<Panic>,
) -> Node {
    tree.settle();
    panics.extend(tree.runtime().take_panics());
    let mut root = tree.snapshot();
    let now = tree.runtime().frame_time_ms();
    layout(&mut root, width as f32, height as f32, fs, measure, None, Some((motion, now)));
    root
}

/// Moves the clock of a render to `time` (fake time, ms), running the callbacks due on the way (E0014 on a real clock).
fn advance_to(tree: &mut Tree<'_, '_>, time: i64, panics: &mut Vec<Panic>) -> Result<(), RenderError> {
    let delta = time - tree.runtime().now_ms();
    tree.runtime().advance(delta).map_err(RenderError::Clock)?;
    panics.extend(tree.runtime().take_panics());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kachel_sema::elements::element_props;
    use kachel_sema::ElementRef;

    /// A box with the layout bounds `b` and the computed values `c`, and no children.
    fn boxed(b: Bounds, c: Computed) -> Node {
        let folded = style::Folded {
            entries: Vec::new(),
            computed: c,
            inherited: Vec::new(),
            inherit: style::Inherit::default(),
        };
        Node {
            kind: Kind::Box,
            props: Vec::new(),
            deps: Vec::new(),
            children: Vec::new(),
            bounds: b,
            painted: Bounds::default(),
            paint_scale: 1.0,
            hovered: false,
            pressed: false,
            focused: false,
            paint: Vec::new(),
            folded: Some(folded),
            animations: Vec::new(),
            ident: Rc::from("0"),
            exiting: false,
            paint_shown: None,
            paint_run: None,
        }
    }

    /// A node scales about the centre of its layout box, then translates; its children paint under its transform (#111).
    /// A box of 100 x 40 scaled 50% has its centre at (50, 20) and is 50 x 20 there, and a translate of 8px moves it to x 33.
    /// A child at (10, 10, 20, 10) paints at (38, 15), 10 x 5. An untransformed node paints its layout box exactly.
    /// A popup takes no room in its parent (#118): a row with a text and a popup lays out as the row with the text alone.
    #[test]
    fn a_popup_takes_no_room_in_its_parent() {
        fn text(label: &str) -> Node {
            let mut node = boxed(Bounds::default(), style::NONE);
            node.kind = Kind::Text { text: label.to_string() };
            node
        }
        fn laid_out(children: Vec<Node>) -> Node {
            let mut row = boxed(Bounds::default(), style::NONE);
            row.kind = Kind::Row;
            row.children = children;
            layout(&mut row, 200.0, 100.0, &mut font_system(), &mut Measure::default(), None, None);
            row
        }
        let mut popup = boxed(Bounds::default(), style::NONE);
        popup.kind = Kind::Popup { placement: Placement::Below, align: Align::Center, offset: 0.0 };
        popup.children.push(text("menu"));
        let without = laid_out(vec![text("label")]);
        let with = laid_out(vec![text("label"), popup]);
        assert_eq!(with.bounds, without.bounds, "the row is as big as without the popup");
        assert_eq!(with.children[0].bounds, without.children[0].bounds, "the text is where it is without the popup");
        assert_eq!(with.children[1].bounds, Bounds::default(), "the popup has no bounds in its parent");
    }

    #[test]
    fn painted_box_scales_about_the_centre_then_translates() {
        let mut c = style::NONE;
        c.scale = 0.5;
        c.translate = [8.0, 0.0];
        let mut root = boxed(Bounds { x: 0.0, y: 0.0, w: 100.0, h: 40.0 }, c);
        root.children.push(boxed(Bounds { x: 10.0, y: 10.0, w: 20.0, h: 10.0 }, style::NONE));
        set_painted(&mut root, (1.0, 0.0, 0.0));
        let p = root.painted;
        assert_eq!((p.x, p.y, p.w, p.h), (33.0, 10.0, 50.0, 20.0));
        assert_eq!(root.paint_scale, 0.5);
        let q = root.children[0].painted;
        assert_eq!((q.x, q.y, q.w, q.h), (38.0, 15.0, 10.0, 5.0));
        assert_eq!(root.children[0].paint_scale, 0.5);
        let mut plain = boxed(Bounds { x: 3.0, y: 4.0, w: 5.0, h: 6.0 }, style::NONE);
        set_painted(&mut plain, (1.0, 0.0, 0.0));
        assert_eq!(plain.painted, plain.bounds, "an untransformed node paints its layout box");
        assert_eq!(plain.paint_scale, 1.0);
    }

    #[test]
    fn builtin_labels_are_element_props() {
        let cases: [(ElementRef, &[&str]); 3] =
            [(ElementRef::Text, TEXT_LABELS), (ElementRef::Button, BUTTON_LABELS), (ElementRef::Panel, PANEL_LABELS)];
        for (element, labels) in cases {
            let names: Vec<&str> = element_props(element).iter().map(|spec| spec.name).collect();
            for label in labels {
                assert!(names.contains(label), "{element:?} reads `{label}`, which its props table lacks");
            }
        }
    }

    #[test]
    fn a_placed_child_sits_at_each_of_the_nine_places_of_the_content_box() {
        // A 10x10 child in a 100x50 content box at (10, 10): the x of a column, the y of a row.
        let content = Bounds { x: 10.0, y: 10.0, w: 100.0, h: 50.0 };
        let at = |place: Place| placed_origin(place, content, (10.0, 10.0), [0.0; 2]);
        assert_eq!(at(Place::TopLeft), (10.0, 10.0));
        assert_eq!(at(Place::TopCenter), (55.0, 10.0));
        assert_eq!(at(Place::TopRight), (100.0, 10.0));
        assert_eq!(at(Place::MiddleLeft), (10.0, 30.0));
        assert_eq!(at(Place::Middle), (55.0, 30.0));
        assert_eq!(at(Place::MiddleRight), (100.0, 30.0));
        assert_eq!(at(Place::BottomLeft), (10.0, 50.0));
        assert_eq!(at(Place::BottomCenter), (55.0, 50.0));
        assert_eq!(at(Place::BottomRight), (100.0, 50.0));
    }

    #[test]
    fn the_offset_moves_a_placed_child_right_and_down() {
        let content = Bounds { x: 10.0, y: 10.0, w: 100.0, h: 50.0 };
        assert_eq!(placed_origin(Place::BottomRight, content, (10.0, 10.0), [-2.0, 2.0]), (98.0, 52.0));
        assert_eq!(placed_origin(Place::TopLeft, content, (10.0, 10.0), [40.0, 30.0]), (50.0, 40.0));
    }
}
