//! Lays a render tree out with taffy (ADR 0018, ADR 0064): the bounds of every node in logical pixels, and the boxes of
//! the popups and panels that the surface sizes itself to.

use super::*;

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

/// Lays `root` out on a surface of `size` (width, height, scale) logical pixels (taffy's flexbox, ADR 0018). The root
/// fills the surface in each dimension where it does not set its own size. A `Text` is measured first and has that size
/// as its leaf size, unless it sets one.
///
/// `laid` is the last layout of the same surface. It is reused at the same size, when the nodes lay out the same
/// (`Laid::reuse`, ADR 0064): the bounds are copied and taffy does not run (`Reused`). Otherwise taffy lays the tree
/// out (`Full`) and the new layout is returned with the pass: the caller stores it once the frame is shown.
///
/// `motion` is the motion of the surface and the frame time (ADR 0067): it runs after `resolve` and before the reuse
/// check, so that the values it shows are the ones laid out.
pub fn layout(
    root: &mut Node,
    size: (f32, f32, f32),
    fs: &mut FontSystem,
    measure: &mut Measure,
    laid: &Laid,
    motion: Option<(&mut motion::Motion, Option<&Node>, i64)>,
) -> (LayoutPass, Option<Laid>) {
    resolve(root, style::Inherit::default());
    // The motion runs before the layout (ADR 0068): an animated length is the shown one when the layout reads it.
    if let Some((motion, last, now)) = motion {
        motion.step(root, last, now);
    }
    lay_out(root, size, fs, measure, laid)
}

/// `layout` of a tree whose styles are folded and whose motion has run: the values its nodes show are the ones laid out. The
/// popups and panels use it, as their size depends on those values (#125).
pub(crate) fn lay_out(
    root: &mut Node,
    size: (f32, f32, f32),
    fs: &mut FontSystem,
    measure: &mut Measure,
    laid: &Laid,
) -> (LayoutPass, Option<Laid>) {
    if laid.reuse(root, size) {
        set_painted(root, (1.0, 0.0, 0.0));
        return (LayoutPass::Reused, None);
    }
    let (width, height, _) = size;
    let mut tree: TaffyTree<f32> = TaffyTree::new();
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
    (LayoutPass::Full, Some(Laid::of(root, size)))
}

/// Sets the painted box and the paint scale of every node, top-down (#111, paint-only transforms). A node scales about the
/// centre of its layout box and then translates; its children paint under its transform. `parent` is the scale and the
/// offset of the parent's transform, `p' = scale * p + offset`, so a child's offset is `parent.scale * local + parent.offset`.
/// An untransformed node (scale 1, no translate) has its layout box exactly.
pub(crate) fn set_painted(node: &mut Node, parent: (f32, f32, f32)) {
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

/// The last layout of a surface, in pre-order: what each node laid out as, and its box (ADR 0064). A layout is reused
/// only at the same size and scale, and only for nodes that lay out the same (`reuse`).
#[derive(Debug, Clone, Default)]
pub(crate) struct Laid {
    /// The size and scale of the layout, `None` before the first one.
    size: Option<(f32, f32, f32)>,
    nodes: Vec<LaidNode>,
}

/// One node of a `Laid`: what it laid out as, the number of its children and the box it got.
#[derive(Debug, Clone)]
struct LaidNode {
    kind: LaidKind,
    computed: Option<Computed>,
    children: usize,
    bounds: Bounds,
    line_w: f32,
}

/// The kind of a node as layout compares it: the text of a `Text`, the component and code of an error node, and nothing
/// else of the other kinds (ADR 0064).
#[derive(Debug, Clone)]
enum LaidKind {
    Text(String),
    Row,
    Column,
    Box,
    Popup,
    Panel,
    Window,
    Component,
    Error { component: String, code: &'static str },
}

impl LaidKind {
    /// The layout kind of `node`.
    fn of(node: &Node) -> LaidKind {
        match &node.data.kind {
            Kind::Text { text } => LaidKind::Text(text.clone()),
            Kind::Row => LaidKind::Row,
            Kind::Column => LaidKind::Column,
            Kind::Box => LaidKind::Box,
            Kind::Popup { .. } => LaidKind::Popup,
            Kind::Panel { .. } => LaidKind::Panel,
            Kind::Window { .. } => LaidKind::Window,
            Kind::Component { .. } => LaidKind::Component,
            Kind::Error { component, code, .. } => LaidKind::Error { component: component.clone(), code },
        }
    }

    /// Whether this is the layout kind of `node`, compared without a copy of its text.
    fn is_of(&self, node: &Node) -> bool {
        match (self, &node.data.kind) {
            (LaidKind::Text(old), Kind::Text { text }) => old == text,
            (LaidKind::Error { component: old, code: old_code }, Kind::Error { component, code, .. }) => {
                old == component && old_code == code
            }
            (LaidKind::Row, Kind::Row)
            | (LaidKind::Column, Kind::Column)
            | (LaidKind::Box, Kind::Box)
            | (LaidKind::Popup, Kind::Popup { .. })
            | (LaidKind::Panel, Kind::Panel { .. })
            | (LaidKind::Window, Kind::Window { .. })
            | (LaidKind::Component, Kind::Component { .. }) => true,
            _ => false,
        }
    }
}

impl Laid {
    /// The layout of `root` after a full layout at `size`: every node with its kind, computed values and box.
    pub(crate) fn of(root: &Node, size: (f32, f32, f32)) -> Laid {
        let mut nodes = Vec::new();
        push_nodes(root, &mut nodes);
        Laid { size: Some(size), nodes }
    }

    /// Whether `root` lays out as this layout does, node by node in pre-order: the same kind, the same computed values
    /// (`layout_eq`) and the same number of children. It does not compare the size of the surface.
    pub(crate) fn matches(&self, root: &Node) -> bool {
        let mut next = 0;
        same_nodes(root, &self.nodes, &mut next) && next == self.nodes.len()
    }

    /// Whether this layout was laid out at `size`.
    pub(crate) fn is_at(&self, size: (f32, f32, f32)) -> bool {
        self.size == Some(size)
    }

    /// Copies the boxes of this layout into `root` and returns true, when the surface has the same `size` and `root`
    /// matches (`matches`). Otherwise `root` is not changed and returns false. It allocates nothing.
    pub(crate) fn reuse(&self, root: &mut Node, size: (f32, f32, f32)) -> bool {
        if !self.is_at(size) || !self.matches(root) {
            return false;
        }
        let mut next = 0;
        copy_bounds(root, &self.nodes, &mut next);
        true
    }
}

/// Appends the layout of `node` and of its children, in pre-order.
fn push_nodes(node: &Node, out: &mut Vec<LaidNode>) {
    out.push(LaidNode {
        kind: LaidKind::of(node),
        computed: node.folded.as_ref().map(|folded| folded.computed),
        children: node.children.len(),
        bounds: node.bounds,
        line_w: node.line_w,
    });
    for child in &node.children {
        push_nodes(child, out);
    }
}

/// Whether `node` and its children lay out as the entries of `laid` from `*next` on do (`Laid::matches`).
fn same_nodes(node: &Node, laid: &[LaidNode], next: &mut usize) -> bool {
    let Some(old) = laid.get(*next) else {
        return false;
    };
    let same_style = match (&node.folded, &old.computed) {
        (Some(folded), Some(computed)) => folded.computed.layout_eq(computed),
        (None, None) => true,
        _ => false,
    };
    if !old.kind.is_of(node) || !same_style || node.children.len() != old.children {
        return false;
    }
    *next += 1;
    node.children.iter().all(|child| same_nodes(child, laid, next))
}

/// Sets the bounds of `node` and its children to the boxes of `laid` from `*next` on, which `same_nodes` has matched.
fn copy_bounds(node: &mut Node, laid: &[LaidNode], next: &mut usize) {
    node.bounds = laid[*next].bounds;
    node.line_w = laid[*next].line_w;
    node.cut = cut_of(node);
    *next += 1;
    for child in &mut node.children {
        copy_bounds(child, laid, next);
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
pub(crate) fn computed(node: &Node) -> Computed {
    node.folded.as_ref().map_or(style::NONE, |folded| folded.computed)
}

/// Folds the style of every node top-down (ADR 0033, point 8): a built-in element takes the values its parent passes on,
/// and a component passes the values of its parent on to its element.
pub(crate) fn resolve(node: &mut Node, parent: style::Inherit) {
    if matches!(node.data.kind, Kind::Component { .. } | Kind::Error { .. }) {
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

/// The taffy margin of the computed margin, as `[top, right, bottom, left]`.
fn margin_rect(m: [f32; 4]) -> taffy::Rect<LengthPercentageAuto> {
    taffy::Rect { top: length(m[0]), right: length(m[1]), bottom: length(m[2]), left: length(m[3]) }
}

/// The size of a content box with the computed padding around it.
fn padded(content: (f32, f32), c: &Computed) -> (f32, f32) {
    (content.0 + c.padding[1] + c.padding[3], content.1 + c.padding[0] + c.padding[2])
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
    tree: &mut TaffyTree<f32>,
    fs: &mut FontSystem,
    measure: &mut Measure,
    surface: (f32, f32),
    root: bool,
) -> NodeId {
    match &node.data.kind {
        Kind::Component { .. } => add(&node.children[0], tree, fs, measure, surface, root),
        Kind::Text { text, .. } => {
            let c = computed(node);
            node.data.look.fonts.warn_unknown(c.font);
            let faces = node.data.look.fonts.pieces(fs, text, c.font, c.font_weight);
            // The line without its padding: a text is cut by its line and the content box it gets (M7-15).
            let line = measure.text_size_pieces(fs, &faces, text, c.text_size, c.font_weight);
            tree.new_leaf_with_context(leaf_style(&c, root, surface, padded(line, &c)), line.0).expect("taffy leaf")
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
        // A popup, a panel or a window takes no room in its parent (#118, #120): inside a surface it is out of the flow, with
        // no taffy children. Its content is laid out on its own surface, where it is the root.
        kind if kind.is_own_surface() && !root => {
            tree.new_leaf(Style { display: taffy::Display::None, ..Default::default() }).expect("taffy leaf")
        }
        Kind::Box | Kind::Popup { .. } | Kind::Panel { .. } | Kind::Window { .. } => {
            let mut c = computed(node);
            // The sizes of a window are wishes to the compositor (ADR 0099): its content gets the size the window has.
            if matches!(node.data.kind, Kind::Window { .. }) {
                (c.width, c.height, c.min_width, c.min_height) = (None, None, None, None);
            }
            let style = container(&c, FlexDirection::Column, root, surface);
            let children: Vec<NodeId> =
                node.children.iter().map(|c| add(c, tree, fs, measure, surface, false)).collect();
            // A placed child of a box is out of the flow (M6-02): taffy takes it out, and `place` sets its bounds.
            if matches!(node.data.kind, Kind::Box) {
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
    match node.data.kind {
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

/// Whether a popup or a panel has the size it had when `old` was laid out (#126): the same layout values and content,
/// and the same explicit size, so `popup_size` would give the same answer. `old` is None for the child's own nodes,
/// which share the data of the last ones (#143): then only the layout is compared.
pub(crate) fn same_popup_size(node: &Node, old: Option<&Node>, laid: &Laid) -> bool {
    let explicit = |node: &Node| (node.data.look.length("width"), node.data.look.length("height"));
    old.is_none_or(|old| explicit(node) == explicit(old)) && laid.matches(node)
}

/// The size a popup takes at its largest (#118), which is also the first size of a window (ADR 0099): its node laid out at max-content, with its `width` and `height` props
/// when they are set. Its children are laid out as the children of a column, and its nested popups are out of the flow.
pub(crate) fn popup_size(node: &Node, fs: &mut FontSystem, measure: &mut Measure) -> (f32, f32) {
    let mut tree: TaffyTree<f32> = TaffyTree::new();
    let style = container(&computed(node), FlexDirection::Column, false, (0.0, 0.0));
    let children: Vec<NodeId> =
        node.children.iter().map(|c| add(c, &mut tree, fs, measure, (0.0, 0.0), false)).collect();
    let top = tree.new_with_children(style, &children).expect("taffy container");
    tree.compute_layout(top, Size { width: AvailableSpace::MaxContent, height: AvailableSpace::MaxContent })
        .expect("taffy layout");
    let size = tree.layout(top).expect("taffy layout").size;
    let width = node.data.look.length("width").unwrap_or(size.width);
    let height = node.data.look.length("height").unwrap_or(size.height);
    // A window opens no smaller than its smallest size (ADR 0099).
    let (width, height) = match node.data.kind {
        Kind::Window { min, .. } => (width.max(min.0), height.max(min.1)),
        _ => (width, height),
    };
    // A surface is at least 1 x 1: a Wayland layer surface of 0 x 0 is a protocol error, so an empty panel is drawn
    // as one pixel on every backend (#182).
    (width.ceil().max(1.0), height.ceil().max(1.0))
}

/// The taffy node of a flex container with the children of `node`.
fn add_children(
    node: &Node,
    style: Style,
    tree: &mut TaffyTree<f32>,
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
pub(crate) fn error_text(component: &str, code: &str) -> String {
    format!("{component}: {code}")
}

/// The content width a text is cut to (M7-15, ADR 0081), or None when it is not cut: its line is more than 1 px wider
/// than the box inside its padding. A cut text is drawn with its end replaced by "…" (`Ellipsize`), so that it ends in
/// its box.
pub(crate) fn cut_of(node: &Node) -> Option<f32> {
    if !matches!(node.data.kind, Kind::Text { .. }) {
        return None;
    }
    let c = computed(node);
    let content = (node.bounds.w - c.padding[1] - c.padding[3]).max(0.0);
    (node.line_w > content + 1.0).then_some(content)
}

/// Sets the bounds of `node`, whose taffy node is `id`, given the absolute origin of its parent's box.
///
/// `top` is true for the root of a surface: a popup there is the root of its own surface, and it is placed like a box. A
/// popup below the root is out of the flow (#118): no bounds, and its children are not placed here.
fn place(node: &mut Node, tree: &TaffyTree<f32>, id: NodeId, parent: (f32, f32), top: bool) {
    let layout = tree.layout(id).expect("taffy layout of a node");
    let x = parent.0 + layout.location.x;
    let y = parent.1 + layout.location.y;
    match node.data.kind {
        Kind::Component { .. } => {
            place(&mut node.children[0], tree, id, parent, top);
            node.bounds = node.children[0].bounds;
        }
        _ if node.data.kind.is_own_surface() && !top => node.bounds = Bounds::default(),
        _ => {
            node.bounds = Bounds { x, y, w: layout.size.width, h: layout.size.height };
            node.line_w = tree.get_node_context(id).copied().unwrap_or(0.0);
            node.cut = cut_of(node);
            let c = computed(node);
            // The content box of a box: inside its padding. A placed child is put in it (M6-02).
            let content = Bounds {
                x: x + c.padding[3],
                y: y + c.padding[0],
                w: layout.size.width - c.padding[1] - c.padding[3],
                h: layout.size.height - c.padding[0] - c.padding[2],
            };
            let is_box = matches!(node.data.kind, Kind::Box);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A box with the layout bounds `b` and the computed values `c`, and no children.
    fn boxed(b: Bounds, c: Computed) -> Node {
        let folded = style::Folded { computed: c, inherited: Vec::new(), inherit: style::Inherit::default() };
        let data = crate::NodeData { kind: Kind::Box, look: Look::default(), id: None, handlers: Handlers::default() };
        let mut node = Node::new(Arc::from("0"), Arc::new(data), Vec::new());
        node.bounds = b;
        node.folded = Some(folded);
        node
    }

    /// A text whose line is more than 1 px wider than its box is cut (M7-15, ADR 0081): `cut` is the content width of the
    /// box. A line within 1 px of its box, or one that fits, is not cut.
    #[test]
    fn a_text_wider_than_its_box_is_cut() {
        fn laid_out(label: &str, max_width: f32) -> Node {
            let mut row = boxed(Bounds::default(), style::NONE);
            Arc::make_mut(&mut row.data).kind = Kind::Row;
            let mut text =
                boxed(Bounds::default(), Computed { text_size: 16.0, max_width: Some(max_width), ..style::NONE });
            Arc::make_mut(&mut text.data).kind = Kind::Text { text: label.to_string() };
            row.children = vec![text];
            // `lay_out` keeps the computed values the test sets; `layout` would fold the (empty) props over them.
            lay_out(&mut row, (400.0, 100.0, 1.0), &mut font_system(), &mut Measure::default(), &Laid::default());
            row
        }
        let title = "a window title that does not fit its button";
        let cut = laid_out(title, 60.0);
        assert_eq!(cut.children[0].bounds.w, 60.0, "the box is the width it is given");
        assert_eq!(cut.children[0].cut, Some(60.0), "a cut text keeps the content width of its box");
        // Taffy gives a box whole pixels, so the widths of the boxes below are whole too.
        let mut fs = font_system();
        let (line, _) = Measure::default().text_size(&mut fs, "short", 16.0, 400);
        let whole = line.ceil();
        assert_eq!(laid_out("short", whole).children[0].cut, None, "a text as wide as its box is not cut");
        assert_eq!(laid_out("short", whole - 1.0).children[0].cut, None, "1 px of difference is not a cut");
        assert_eq!(laid_out("short", whole - 2.0).children[0].cut, Some(whole - 2.0), "more than 1 px is a cut");
        // The padding is not part of the line: a padded text is cut by its line and its content box, not by its
        // padding.
        let padded =
            Computed { padding: [0.0, 8.0, 0.0, 8.0], text_size: 16.0, max_width: Some(whole + 16.0), ..style::NONE };
        let mut row = boxed(Bounds::default(), style::NONE);
        Arc::make_mut(&mut row.data).kind = Kind::Row;
        let mut text = boxed(Bounds::default(), padded);
        Arc::make_mut(&mut text.data).kind = Kind::Text { text: "short".to_string() };
        row.children = vec![text];
        lay_out(&mut row, (400.0, 100.0, 1.0), &mut font_system(), &mut Measure::default(), &Laid::default());
        assert_eq!(row.children[0].cut, None, "a padded text that fits its content box is not cut");
    }

    /// A node scales about the centre of its layout box, then translates; its children paint under its transform (#111).
    /// A box of 100 x 40 scaled 50% has its centre at (50, 20) and is 50 x 20 there, and a translate of 8px moves it to x 33.
    /// A child at (10, 10, 20, 10) paints at (38, 15), 10 x 5. An untransformed node paints its layout box exactly.
    /// A popup takes no room in its parent (#118): a row with a text and a popup lays out as the row with the text alone.
    #[test]
    fn a_popup_takes_no_room_in_its_parent() {
        fn text(label: &str) -> Node {
            let mut node = boxed(Bounds::default(), style::NONE);
            Arc::make_mut(&mut node.data).kind = Kind::Text { text: label.to_string() };
            node
        }
        fn laid_out(children: Vec<Node>) -> Node {
            let mut row = boxed(Bounds::default(), style::NONE);
            Arc::make_mut(&mut row.data).kind = Kind::Row;
            row.children = children;
            layout(&mut row, (200.0, 100.0, 1.0), &mut font_system(), &mut Measure::default(), &Laid::default(), None);
            row
        }
        let mut popup = boxed(Bounds::default(), style::NONE);
        Arc::make_mut(&mut popup.data).kind =
            Kind::Popup { placement: Placement::Below, align: Align::Center, offset: 0.0 };
        popup.children.push(text("menu"));
        let without = laid_out(vec![text("label")]);
        let with = laid_out(vec![text("label"), popup]);
        assert_eq!(with.bounds, without.bounds, "the row is as big as without the popup");
        assert_eq!(with.children[0].bounds, without.children[0].bounds, "the text is where it is without the popup");
        assert_eq!(with.children[1].bounds, Bounds::default(), "the popup has no bounds in its parent");
    }

    /// An empty panel or popup (no children, no `width` or `height`) has no size of its own; its surface is still at
    /// least 1 x 1, so that a Wayland layer surface is never 0 x 0 (a protocol error) and a headless run does not fail.
    #[test]
    fn an_empty_popup_is_at_least_one_pixel() {
        let mut popup = boxed(Bounds::default(), style::NONE);
        Arc::make_mut(&mut popup.data).kind =
            Kind::Popup { placement: Placement::Below, align: Align::Center, offset: 0.0 };
        assert_eq!(popup_size(&popup, &mut font_system(), &mut Measure::default()), (1.0, 1.0));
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

    /// A layout is reused only for the nodes it was made for (ADR 0064): the same texts, paddings and child count, at the same
    /// size. A colour is a paint value, so it changes no layout and the layout is reused.
    #[test]
    fn a_layout_is_reused_only_for_the_same_nodes() {
        fn text(label: &str, padding: f32, color: [u8; 4]) -> Node {
            let mut c = style::NONE;
            c.padding = [padding; 4];
            c.color = color;
            let mut node = boxed(Bounds::default(), c);
            Arc::make_mut(&mut node.data).kind = Kind::Text { text: label.to_string() };
            node
        }
        fn row(children: Vec<Node>) -> Node {
            let mut row = boxed(Bounds::default(), style::NONE);
            Arc::make_mut(&mut row.data).kind = Kind::Row;
            row.children = children;
            row
        }
        let size = (200.0, 100.0, 1.0);
        // The boxes are set by hand: a laid-out tree would be folded again from its look, which these nodes do not have.
        let mut laid_tree = row(vec![text("label", 2.0, [0; 4])]);
        laid_tree.children[0].bounds = Bounds { x: 1.0, y: 2.0, w: 30.0, h: 10.0 };
        let laid = Laid::of(&laid_tree, size);

        let mut same = row(vec![text("label", 2.0, [0; 4])]);
        assert!(laid.reuse(&mut same, size), "the same nodes reuse the layout");
        assert_eq!(same.children[0].bounds, laid_tree.children[0].bounds, "the boxes are copied");
        assert!(!laid.reuse(&mut row(vec![text("other", 2.0, [0; 4])]), size), "another text");
        assert!(!laid.reuse(&mut row(vec![text("label", 3.0, [0; 4])]), size), "another padding");
        assert!(
            !laid.reuse(&mut row(vec![text("label", 2.0, [0; 4]), text("label", 2.0, [0; 4])]), size),
            "a child more"
        );
        assert!(!laid.reuse(&mut row(vec![text("label", 2.0, [0; 4])]), (300.0, 100.0, 1.0)), "another size");
        assert!(laid.reuse(&mut row(vec![text("label", 2.0, [9; 4])]), size), "another colour is paint only");
    }
}
