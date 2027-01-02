//! The element tree of a shell (SPEC 10.1, 10.4, ADR 0022, ADR 0023). An element description from the interpreter
//! becomes an
//! instance tree (`Builder`): components run their bodies, built-ins become nodes. A component that panics while it is
//! built is replaced by an error node. Taffy lays the tree out in logical pixels (`layout`), the painter draws it
//! (`paint`), and `scene` describes it as JSON.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use kachel_ir::{text_of, to_json_value, Component, ElementKind, Owned, Panic, Program, Runtime, Ty};
use kachel_render::{font_system, FontSystem, Measure, Painter};
use serde_json::{json, Map, Value as Json};
use style::{Computed, Place, State};
use taffy::prelude::*;
use taffy::Position as TaffyPosition;

pub use backend::{
    BackendEvent, Button, Display, Headless, NoDisplay, Paste, PointerAction, PopupDesc, SurfaceBackend, SurfaceDesc,
    SurfaceId, Token, WindowDesc,
};
pub use engine::{Engine, EngineState};
pub use inspect::{base64, default_socket, socket_dir, unbase64, Inspector};
pub use link::{Render, RenderSettings};
pub use reload::{CarriedState, Carry, Check, QUIET_MS};
pub use shell::{Shell, SurfaceView};
pub use tree::{StateError, Tree};

mod backend;
mod engine;
mod facts;
mod field;
mod fonts;
mod frame_log;
mod inspect;
mod layout;
mod link;
mod look;
mod message;
mod motion;
pub use motion::reduced_from_env;
mod paint;
mod paint_nodes;
pub use facts::{Fact, Facts};
use field::Field;
use fonts::Fonts;
use layout::*;
use look::Look;
use paint::PaintItem;
use paint_nodes::*;
mod positioner;
mod raster;
mod reload;
mod render_side;
mod render_tree;
mod shell;
mod strip;
mod style;
mod tree;

/// A component instance: its id (unique within one tree, the root is 0), its name, its path (`Counter/Row[1]`, SPEC
/// 10.2),
/// and the values of its `state` and `derived` declarations by name.
#[derive(Debug, Clone)]
pub struct Scope {
    pub id: usize,
    pub component: String,
    pub path: String,
    pub state: Vec<(Arc<str>, Owned)>,
    pub derived: Vec<(Arc<str>, Owned)>,
}

/// How the children of a flex container line up across its cross axis (`items`), and how
/// one child lines up on its own (`align_self`; `Stretch` is only written there).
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

/// What a node of the instance tree is. The look of an element is its computed values (ADR 0033), not a field here.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// `Text`: one line of text.
    Text { text: String },
    /// `Row`: children in a row.
    Row,
    /// `Column`: children in a column.
    Column,
    /// `Box`: children in a column.
    Box,
    /// `Scroll` (ADR 0100): its children lie in a column, or in a row when `horizontal`, and show only the part of them
    /// that its box holds; the offset is kept by the render tree (`Node::scroll`).
    Scroll { horizontal: bool },
    /// `TextField` (ADR 0101, #254): one line of the program's `text`; `placeholder` shows while the text is empty.
    /// With `autofocus` a new field takes the keyboard focus. With `secret` it shows a dot for each character (ADR 0119).
    TextField { text: String, placeholder: String, autofocus: bool, secret: bool },
    /// `Popup` (#118): anchored to its parent element, with its children as its content. `offset` is in logical pixels.
    Popup { placement: Placement, align: Align, offset: f32 },
    /// `Panel` (#120): a surface of its own, placed on its output. `margin` is the gap to the anchored edges and
    /// `exclusive_zone` the space it reserves, in logical pixels. `click_through` (ADR 0114) lets the pointer pass the panel
    /// to what is below it: its surface takes no pointer input.
    Panel { position: Position, margin: f32, keyboard: Keyboard, exclusive_zone: f32, click_through: bool },
    /// `Window` (ADR 0099): an ordinary window of the compositor, which decides its size. `min` is the smallest size, in
    /// logical pixels (0 where none is set).
    Window { title: String, app_id: String, min: (f32, f32) },
    /// A component instance, by its name. Its only child is the element the component returned; its scope (path, state
    /// and
    /// derived values) is in the facts of the node (#142).
    Component { component: String },
    /// A component that panicked while it was built: its subtree is replaced by this node (ADR 0009 point 5, ADR 0023).
    Error { component: String, code: &'static str, message: String, at: String },
}

impl Kind {
    /// Whether the node is drawn on a surface of its own, out of its parent's flow (#118, #120): a popup, a panel or a
    /// window. Such a node takes no room in its parent, gets no input there and is painted on its own surface.
    pub(crate) fn is_own_surface(&self) -> bool {
        matches!(self, Kind::Popup { .. } | Kind::Panel { .. } | Kind::Window { .. })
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

/// The plain data of one node that comes from the program (ADR 0078). A frame that does not change it shares it.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeData {
    pub kind: Kind,
    /// The look of the node: its look properties, blocks and motions as plain data (ADR 0078), read once per snapshot.
    pub(crate) look: Look,
    /// The `id` prop of the element (#121): the string the program gave it. `None` for a component and when there is
    /// none.
    pub(crate) id: Option<String>,
    /// Which handler props the node has (ADR 0078), read by `hit`, `pressed_at`, `focus_from` and the dismissals.
    pub(crate) handlers: Handlers,
}

/// A node of the instance tree. The program's side of it (its props, the signals its bindings read and the scope of a
/// component) is its `Fact`, by identity (ADR 0078); `bounds` is set by `layout`.
#[derive(Debug, Clone)]
pub struct Node {
    /// The plain data of the node that comes from the program (ADR 0078). A frame that does not change it shares it.
    pub data: Arc<NodeData>,
    pub children: Vec<Node>,
    pub bounds: Bounds,
    /// The box the node paints and hit-tests in: `bounds` under the transforms of the node and its ancestors (#111).
    /// Set
    /// by `layout` (`set_painted`); equal to `bounds` for an untransformed node.
    pub(crate) painted: Bounds,
    /// The width of the line of a text, in logical pixels, as layout measured it (0 for the other kinds).
    pub(crate) line_w: f32,
    /// The content width a text is cut to (M7-15, ADR 0081): Some when its line is wider than its box, else None.
    pub(crate) cut: Option<f32>,
    /// The product of the scales of the node and its ancestors: the factor of its radius, its paint layers and its text
    /// size
    /// on paint.
    pub(crate) paint_scale: f32,
    /// The pointer is over the node or a node below it (SPEC 11.4), set by the surface before `layout`.
    pub(crate) hovered: bool,
    /// The node is pressed by the pointer (SPEC 11.4), set by the surface before `layout`.
    pub(crate) pressed: bool,
    /// The node is the focused node of its surface (#115): the last click that reached a node with `on_key` set it.
    /// Set by `mark`, before `layout`.
    pub(crate) focused: bool,
    /// The focus of the node is shown (#251): for the `focused` block, false until the keyboard moved it.
    pub(crate) focus_shown: bool,
    /// The folded style, with the values inherited from the parent (set by `layout`; `None` for a component and an
    /// error).
    pub(crate) folded: Option<style::Folded>,
    /// The animations running on the node in this frame (ADR 0067, ADR 0077), set by `Motion::step`. Empty when none
    /// runs.
    pub(crate) animations: Vec<motion::Animation>,
    /// The identity of the node, stable across the frames of a surface (#112, ADR 0069): the identity of its parent,
    /// `/`,
    /// and its segment (its index among the entries of its parent, or `[key]` and its index for a node of a region).
    /// The
    /// root is `0`. Motion keys its state by it, where a path would shift when a sibling is toggled.
    pub ident: Arc<str>,
    /// The birth of the node in the program's tree (ADR 0078): an event names it, so that it reaches no later node of
    /// the
    /// same identity.
    pub(crate) birth: tree::Birth,
    /// The node is leaving (#112, ADR 0069): a ghost of an `exiting` modifier. It takes space in the layout, and it
    /// gets no
    /// pointer input (`hit` and `topmost` skip it and its subtree).
    pub(crate) exiting: bool,
    /// The part of a `Scroll` that its layout and offset give (ADR 0100); `None` for the other kinds.
    pub(crate) scroll: Option<Scrolled>,
    /// The state of a `TextField` (ADR 0101, #254): its cursor and the offset of its text; `None` for the other kinds.
    pub(crate) field: Option<Field>,
    /// The paint stack the motion shows while a stack runs (M6-07): its layers with their alphas; `None` paints the
    /// node's own
    /// stack.
    pub(crate) paint_shown: Option<Vec<(PaintItem, f32)>>,
    /// The run of the paint stack, as the scene shows it (M6-07): its mode, progress and driver kind. `None` when no
    /// run runs.
    pub(crate) paint_run: Option<motion::PaintRun>,
    /// The effect the motion shows while its stack runs (#174); `None` shows the node's own `effect`.
    pub(crate) effect_shown: Option<paint::EffectItem>,
    /// A run of the motion is going on the node: `Motion::advance` looks at it. Set by `visit`.
    pub(crate) moving: bool,
    /// The node shows its `starting` values until the picture of its `paint` is there (ADR 0091).
    pub(crate) waiting: bool,
}

impl Node {
    /// A node with its identity, its data and its children, and the state `layout` and the motion set later: a fresh
    /// node, as `Tree::nodes` makes it.
    pub(crate) fn new(ident: Arc<str>, data: Arc<NodeData>, children: Vec<Node>) -> Node {
        let field = match &data.kind {
            Kind::TextField { text, .. } => Some(Field::of(text)),
            _ => None,
        };
        Node {
            data,
            children,
            bounds: Bounds::default(),
            painted: Bounds::default(),
            line_w: 0.0,
            cut: None,
            paint_scale: 1.0,
            hovered: false,
            pressed: false,
            focused: false,
            focus_shown: false,
            folded: None,
            animations: Vec::new(),
            ident,
            birth: tree::Birth::default(),
            exiting: false,
            scroll: None,
            field,
            paint_shown: None,
            paint_run: None,
            effect_shown: None,
            moving: false,
            waiting: false,
        }
    }

    /// The node with the birth `birth`.
    pub(crate) fn born(self, birth: tree::Birth) -> Node {
        Node { birth, ..self }
    }
}

/// The extent of a `Scroll` along its axis, in logical pixels (ADR 0100): the size of its box (`visible`), the size of
/// its content with the padding at its end (`content`, never less than `visible`), and the offset the content is moved
/// by, from 0 to `content - visible`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Scrolled {
    pub(crate) offset: f32,
    pub(crate) visible: f32,
    pub(crate) content: f32,
}

/// The track and the thumb of the bar of a `Scroll` along its axis, in logical pixels (ADR 0100, #253): the track is
/// the box less 2 px at each end, the thumb is `visible / content` of it, at least 24 px and at most the track. None
/// when the content does not go beyond the box by more than 0.5 px, or when the box has no track.
fn bar_span(scroll: Scrolled) -> Option<(f32, f32)> {
    const INSET: f32 = 2.0;
    const MIN_THUMB: f32 = 24.0;
    let Scrolled { visible, content, .. } = scroll;
    if content - visible <= 0.5 {
        return None;
    }
    let track = (visible - 2.0 * INSET).max(0.0);
    if track <= 0.0 {
        return None;
    }
    Some((track, (track * visible / content).max(MIN_THUMB).min(track)))
}

/// The bar of a `Scroll` in logical pixels, before the transforms of the node (ADR 0100, #253): a thumb of `width` at
/// the end edge of the box (the bottom edge when `horizontal`), 2 px in from the edges, at the place the offset gives
/// (`bar_span`). None when there is no bar, or when `width` is 0.
pub(crate) fn bar_rect(bounds: Bounds, scroll: Scrolled, horizontal: bool, width: f32) -> Option<Bounds> {
    const INSET: f32 = 2.0;
    let (track, thumb) = bar_span(scroll).filter(|_| width > 0.0)?;
    let Scrolled { offset, visible, content } = scroll;
    let extra = content - visible;
    let place = (track - thumb) * offset.clamp(0.0, extra) / extra;
    Some(if horizontal {
        Bounds { x: bounds.x + INSET + place, y: bounds.y + bounds.h - INSET - width, w: thumb, h: width }
    } else {
        Bounds { x: bounds.x + bounds.w - INSET - width, y: bounds.y + INSET + place, w: width, h: thumb }
    })
}

/// The offset that a way of `way` logical pixels along the bar makes from the offset `at` (ADR 0100, point 5, #253):
/// the thumb travels `track - thumb` for the content's extent beyond the box, so the offset moves `way` times that
/// extent over the travel. The offset is not limited here. `at` when the bar has no travel.
pub(crate) fn bar_offset(scroll: Scrolled, at: f32, way: f32) -> f32 {
    let Some((track, thumb)) = bar_span(scroll) else { return at };
    let travel = track - thumb;
    if travel <= 0.0 {
        return at;
    }
    at + way * (scroll.content - scroll.visible) / travel
}

/// Which handler props a node has (ADR 0078, #117, #115, #125): each flag is true when the prop is there and is a
/// function.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Handlers {
    /// `on_click`.
    pub(crate) click: bool,
    /// `on_right_click` (ADR 0109).
    pub(crate) right: bool,
    /// `on_middle_click` (ADR 0109).
    pub(crate) middle: bool,
    /// `on_wheel` (ADR 0109).
    pub(crate) wheel: bool,
    /// `on_hover`.
    pub(crate) hover: bool,
    /// `on_drag`.
    pub(crate) drag: bool,
    /// `on_key`.
    pub(crate) key: bool,
    /// `on_dismiss`.
    pub(crate) dismiss: bool,
    /// `on_close`.
    pub(crate) close: bool,
    /// `on_submit` of a `TextField` (ADR 0101, #254): Return in the field hands its text to it.
    pub(crate) submit: bool,
    /// A stop of the keyboard focus (#251, ADR 0101): a built-in element with `focusable`, or without it and with
    /// `on_click`.
    /// Only `element_handlers` sets it; a component never is a stop.
    pub(crate) stop: bool,
    /// The `in_view` prop of a built-in element (#286): the element is scrolled into view when it is new as such
    /// (ADR 0100, settled in #286). Set by `element_handlers`; a component is never in view.
    pub(crate) in_view: bool,
}

/// The handlers of an element or a component with the props `props`.
pub(crate) fn handlers_of(props: &[(Arc<str>, Owned)]) -> Handlers {
    let is_function = |label: &str| prop(props, label).is_some_and(|value| matches!(value.info().ty(), Ty::Fn(..)));
    Handlers {
        click: is_function("on_click"),
        right: is_function("on_right_click"),
        middle: is_function("on_middle_click"),
        wheel: is_function("on_wheel"),
        hover: is_function("on_hover"),
        drag: is_function("on_drag"),
        key: is_function("on_key"),
        dismiss: is_function("on_dismiss"),
        close: is_function("on_close"),
        submit: is_function("on_submit"),
        stop: false,
        in_view: false,
    }
}

/// The handlers of a built-in element of `kind` with the props `props` (#251): `stop` is `focusable` when the element
/// sets it, else whether it has an `on_click`, or it is a `TextField`, which is a stop of Tab unless it says otherwise
/// (ADR 0101, point 8).
pub(crate) fn element_handlers(kind: ElementKind, props: &[(Arc<str>, Owned)]) -> Handlers {
    let mut handlers = handlers_of(props);
    handlers.stop = match prop(props, "focusable") {
        Some(value) => value.words()[0] != 0,
        None => handlers.click || kind == ElementKind::TextField,
    };
    handlers.in_view = prop(props, "in_view").is_some_and(|value| value.words()[0] != 0);
    handlers
}

/// The text and size of an error node (ADR 0023): the component and the code, in white on a red background.
const ERROR_TEXT_SIZE: f32 = 12.0;
const ERROR_BACKGROUND: [u8; 4] = [0xbf, 0x61, 0x6a, 0xff];
const WHITE: [u8; 4] = [0xff, 0xff, 0xff, 0xff];

/// The labels of the props that `builtin_kind` reads per element. The test checks each one against the element props
/// table (`kachel_sema::elements`), so a label read here that the table lacks fails the suite. Test-only:
/// `builtin_kind`
/// spells the labels out, because its `Kind` fields are typed.
#[cfg(test)]
const TEXT_LABELS: &[&str] = &["text"];
#[cfg(test)]
const PANEL_LABELS: &[&str] = &["position", "margin", "keyboard", "exclusive_zone", "click_through"];
#[cfg(test)]
const WINDOW_LABELS: &[&str] = &["title", "app_id", "min_width", "min_height"];

/// The app id of a window that sets none.
const DEFAULT_APP_ID: &str = "kachel";

/// The kind of a built-in element with its props (SPEC 10.1). Sema gives every prop a value: the defaults are in the
/// lowered element. A component is not built-in.
fn builtin_kind(kind: ElementKind, props: &[(Arc<str>, Owned)]) -> Kind {
    match kind {
        ElementKind::Text => Kind::Text { text: text_prop(props, "text") },
        ElementKind::TextField => Kind::TextField {
            text: text_prop(props, "text"),
            placeholder: text_prop(props, "placeholder"),
            autofocus: bool_prop(props, "autofocus"),
            secret: bool_prop(props, "secret"),
        },
        ElementKind::Row => Kind::Row,
        ElementKind::Column => Kind::Column,
        ElementKind::Box => Kind::Box,
        ElementKind::Scroll => Kind::Scroll { horizontal: bool_prop(props, "horizontal") },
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
            click_through: prop(props, "click_through").is_some_and(|value| value.words()[0] != 0),
        },
        ElementKind::Window => Kind::Window {
            title: text_prop(props, "title"),
            app_id: prop(props, "app_id").and_then(text_of).unwrap_or(DEFAULT_APP_ID).to_string(),
            min: (
                opt_length(props, "min_width").unwrap_or(0.0).max(0.0),
                opt_length(props, "min_height").unwrap_or(0.0).max(0.0),
            ),
        },
        ElementKind::Component(_) | ElementKind::ComponentInstance { .. } => {
            unreachable!("a component is built by its instance")
        }
    }
}

pub(crate) fn prop<'v>(props: &'v [(Arc<str>, Owned)], label: &str) -> Option<&'v Owned> {
    props.iter().find(|(l, _)| &**l == label).map(|(_, v)| v)
}

/// A `Bool` prop; false when the element does not have it (an optional prop that was left out).
fn bool_prop(props: &[(Arc<str>, Owned)], label: &str) -> bool {
    prop(props, label).is_some_and(|value| value.words()[0] != 0)
}

/// A `Length` prop in logical pixels, if the element has it.
pub(crate) fn opt_length(props: &[(Arc<str>, Owned)], label: &str) -> Option<f32> {
    match prop(props, label).map(|value| (value.info().ty(), value.words()[0])) {
        Some((Ty::Length, bits)) => Some(f64::from_bits(bits) as f32),
        _ => None,
    }
}

fn text_prop(props: &[(Arc<str>, Owned)], label: &str) -> String {
    prop(props, label).and_then(text_of).map_or_else(String::new, str::to_string)
}

/// The `placement` prop of a `Popup`: the tag of the prelude's `Placement` (`Below` is 0). Sema gives every prop a
/// value.
fn placement_prop(props: &[(Arc<str>, Owned)]) -> Placement {
    match prop(props, "placement").map(Owned::tag) {
        Some(1) => Placement::Above,
        Some(2) => Placement::Left,
        Some(3) => Placement::Right,
        _ => Placement::Below,
    }
}

/// The `align` prop of a `Popup`: the tag of the prelude's `Align` (`Start` is 0, `Center` 1, `End` 2).
/// `Stretch` and `Between` place a popup at the `Center`, as the default.
fn align_prop(props: &[(Arc<str>, Owned)]) -> Align {
    match prop(props, "align").map(Owned::tag) {
        Some(0) => Align::Start,
        Some(2) => Align::End,
        _ => Align::Center,
    }
}

/// The `position` prop of a `Panel`: the tag of the prelude's `Position` (`TopLeft` is 0, in declaration order).
fn position_prop(props: &[(Arc<str>, Owned)]) -> Position {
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
fn keyboard_prop(props: &[(Arc<str>, Owned)]) -> Keyboard {
    match prop(props, "keyboard").map(Owned::tag) {
        Some(0) => Keyboard::Never,
        Some(2) => Keyboard::Exclusive,
        _ => Keyboard::OnDemand,
    }
}

/// Puts `"reduced_motion": true` at the top of a scene when Reduce Motion is on (#124). The key is absent when it is
/// off, so
/// the scenes of the other runs do not change.
pub(crate) fn mark_reduced_motion(scene: &mut Json, reduced: bool) {
    if let (true, Json::Object(map)) = (reduced, scene) {
        map.insert("reduced_motion".into(), json!(true));
    }
}

/// The scene JSON of a laid-out tree (ADR 0022): the surface size and scale, and the nodes with their type, bounds and
/// props (as the std/json mapping writes them).
pub fn scene(root: &Node, facts: &Facts, width: u32, height: u32, scale: f32) -> Json {
    let scene = json!({
        "size": {"w": width, "h": height},
        "scale": scale,
        "root": node_json(root, facts),
    });
    // The secret texts of the tree are not written in any scene (ADR 0119, point 6): this covers the out.json of a run.
    inspect::conceal_secrets(scene, root)
}

/// The `id` prop of a built-in element (#121): the string the program gave it, or `None` when it has none. A
/// component's
/// own props are not ids, so a component node has none.
pub(crate) fn node_id(node: &Node) -> Option<String> {
    node.data.id.clone()
}

/// The `id` of an element from its props (#121): the string the program gave it, or `None` when it has none.
pub(crate) fn id_of(props: &[(Arc<str>, Owned)]) -> Option<String> {
    match to_json_value(prop(props, "id")?) {
        Json::String(id) => Some(id),
        _ => None,
    }
}

/// The ids that more than one node of a surface's tree has (W0015, #121), each with the paths of its nodes in tree
/// order.
/// Ids are listed in the order of their first node. An exiting node and its subtree are left out: an element that
/// leaves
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
        !node.exiting && (node.data.id.is_some() || node.children.iter().any(has_id))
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
    match &node.data.kind {
        Kind::Text { .. } => ("Text".to_string(), false),
        Kind::Row => ("Row".to_string(), false),
        Kind::Column => ("Column".to_string(), false),
        Kind::Box => ("Box".to_string(), false),
        Kind::Scroll { .. } => ("Scroll".to_string(), false),
        Kind::TextField { .. } => ("TextField".to_string(), false),
        Kind::Popup { .. } => ("Popup".to_string(), false),
        Kind::Panel { .. } => ("Panel".to_string(), false),
        Kind::Window { .. } => ("Window".to_string(), false),
        Kind::Component { component } => (component.clone(), true),
        Kind::Error { .. } => ("Error".to_string(), false),
    }
}

/// The `text` prop of a node, as the scene shows it (`find text=`, #121), or `None` when it has none.
pub(crate) fn node_text(node: &Node, facts: &Facts) -> Option<String> {
    let (_, value) = fact_of(node, facts).props.iter().find(|(label, _)| &**label == "text")?;
    match to_json_value(value) {
        Json::String(text) => Some(match &node.data.kind {
            Kind::TextField { secret, .. } => field::shown(&text, *secret).into_owned(),
            _ => text,
        }),
        _ => None,
    }
}

/// The fact of a node: its props, bindings and scope as the program has them. Every node of a tree has one.
fn fact_of<'f>(node: &Node, facts: &'f Facts) -> &'f Fact {
    facts.get(&node.ident).expect("a node has its facts")
}

/// The `paint` prop of a node as the scene shows it (`props.paint`): the shader paints it holds when no motion shows
/// them (`record`, #187). Null without a `paint` prop.
pub(crate) fn paint_prop(node: &Node, facts: &Facts) -> Json {
    let fact = fact_of(node, facts);
    match fact.props.iter().find(|(label, _)| &**label == "paint") {
        Some((_, value)) => scene_value(value, &fact.images),
        None => Json::Null,
    }
}

fn node_json(node: &Node, facts: &Facts) -> Json {
    let (kind, component) = kind_of(node);
    let fact = fact_of(node, facts);
    let mut props = Map::new();
    match &node.data.kind {
        Kind::Error { component, code, message, at } => {
            props.insert("component".into(), json!(component));
            props.insert("code".into(), json!(code));
            props.insert("message".into(), json!(message));
            props.insert("at".into(), json!(at));
        }
        _ => {
            // The computed values are shown as the node's `computed` (ADR 0033), not as a prop. A `$` prop is a motion
            // binding
            // of the site (`$motion:`, ADR 0068), read by the UI, not a prop of the element.
            // `id` (#121) is shown as the node's own `id`, not as a prop. An empty `paint` (M6, ADR 0076) is the
            // default, which
            // is left out, so the scenes of the programs that do not paint stay the same. The
            // `hover`, `focused`, `pressed`, `starting` and `exiting` blocks (M6, ADR 0076; #139; #251) are shown under
            // `modifiers`.
            let has_id = node_id(node).is_some();
            for (label, value) in fact.props.iter().filter(|(label, value)| {
                let default_paint =
                    &**label == "paint" && matches!(value.info().ty(), Ty::Array(_)) && value.array_len() == 0;
                let block = matches!(&**label, "hover" | "focused" | "pressed" | "starting" | "exiting");
                &**label != "style"
                    && &**label != "effect"
                    && !label.starts_with('$')
                    && !(has_id && &**label == "id")
                    && !default_paint
                    && !block
            }) {
                props.insert(label.to_string(), scene_value(value, &fact.images));
            }
            // A secret field's `text` prop is shown as dots (ADR 0119, point 5).
            if let (Kind::TextField { secret: true, .. }, Some(Json::String(text))) =
                (&node.data.kind, props.get("text").cloned())
            {
                props.insert("text".into(), json!(field::shown(&text, true)));
            }
        }
    }
    let bounds = node.bounds;
    let children: Vec<Json> = node.children.iter().map(|child| node_json(child, facts)).collect();
    let bindings: Map<String, Json> =
        fact.deps.iter().map(|(label, names)| (label.to_string(), json!(names))).collect();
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
    // The state of a `TextField` (ADR 0101, #254): its text, placeholder, cursor (in clusters) and offset, and its
    // selection (#255): null, or the start and the end in clusters. A secret text is shown as dots (ADR 0119, point 5).
    if let (Kind::TextField { placeholder, secret, .. }, Some(field)) = (&node.data.kind, &node.field) {
        // The prop of the node is the newer one: the placed field may still have the secret of the last layout.
        let shown = field::shown(&field.text, *secret);
        let cursor = field::clusters_before(&field.text, field.cursor);
        let selection = field.selection().map_or(Json::Null, |range| {
            let (start, end) =
                (field::clusters_before(&field.text, range.start), field::clusters_before(&field.text, range.end));
            json!({"start": start, "end": end})
        });
        out["field"] = json!({
            "text": &*shown, "placeholder": placeholder, "cursor": cursor, "offset": field.offset,
            "selection": selection,
        });
    }
    // A `starting` block is active while a run of kind `starting` runs on the node, an `exiting` block on a ghost
    // (#139).
    let starting = node.waiting || node.animations.iter().any(|a| a.kind == "starting");
    let modifiers: Vec<Json> = [
        ("hover", node.hovered),
        ("focused", node.focus_shown),
        ("pressed", node.pressed),
        ("starting", starting),
        ("exiting", node.exiting),
    ]
    .into_iter()
    .filter_map(|(kind, active)| {
        let (_, block) = fact.props.iter().find(|(label, _)| &**label == kind)?;
        Some(json!({"kind": kind, "active": active, "props": scene_value(block, &fact.images)}))
    })
    .collect();
    if !modifiers.is_empty() {
        out["modifiers"] = Json::Array(modifiers);
    }
    // The `effect` of the node (#174) is shown as the node's own `effect`, not as a prop; it changes neither layout nor
    // paint.
    // While its stack runs, the effect shows the arguments the motion gives it (`effect_shown`); else the effect of the
    // node's effective props, with the block the node's state holds (#174).
    if let Some(shown) = &node.effect_shown {
        out["effect"] = paint::effect_json(&shown.file, &shown.args, shown.margin);
    } else {
        let state = style::State::of(node);
        if let Some(item) = paint::effect_item(&style::effective_props(&node.data.look, state)) {
            out["effect"] = paint::effect_json(&item.file, &item.args, item.margin);
        }
    }
    if node.painted != bounds {
        let painted = node.painted;
        out["painted"] = json!({"x": painted.x, "y": painted.y, "w": painted.w, "h": painted.h});
    }
    if let Some(scope) = &fact.scope {
        let object = out.as_object_mut().expect("the node is an object");
        object.insert("path".into(), json!(scope.path));
        object.insert("state".into(), named_values(&scope.state));
        object.insert("derived".into(), named_values(&scope.derived));
    }
    if let Some(scroll) = &node.scroll {
        let axis = if matches!(node.data.kind, Kind::Scroll { horizontal: true }) { "horizontal" } else { "vertical" };
        let object = out.as_object_mut().expect("the node is an object");
        // The bar: its thumb in the coordinates of `painted`, or null when there is none (ADR 0100, #253).
        let bar = paint_nodes::bar_of(node, &computed(node))
            .map_or(Json::Null, |bar| json!({"x": bar.x, "y": bar.y, "width": bar.w, "height": bar.h}));
        let (offset, visible, content) = (scroll.offset, scroll.visible, scroll.content);
        object.insert(
            "scroll".into(),
            json!({"axis": axis, "offset": offset, "visible": visible, "content": content, "bar": bar}),
        );
    }
    if let Some(folded) = &node.folded {
        let object = out.as_object_mut().expect("the node is an object");
        let mut computed = computed_json(&node.data.kind, &folded.computed, &folded.inherited, &node.data.look.fonts);
        // A text whose line is cut to its box says so; the key is absent otherwise (M7-15, ADR 0081).
        if node.cut.is_some() {
            computed["ellipsis"] = json!(true);
        }
        object.insert("computed".into(), computed);
    }
    if let Some(id) = node_id(node) {
        out["id"] = json!(id);
    }
    if node.waiting {
        out["waits_for_picture"] = json!(true);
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

/// The computed values as the scene shows them (ADR 0033): padding and margin as `[top, right, bottom, left]`, the flex
/// factors, the sizes that are set, the `direction`, `gap`, `justify` and `items` of a flex container (`Row`, `Column`,
/// `Box`), the `color` of a text, and the `bar_width` and `bar_color` of a `Scroll` when they are set (#253). Unset,
/// the bar's defaults are applied where it is painted, so they are not in the scene.
fn computed_json(kind: &Kind, c: &Computed, inherited: &[&str], fonts: &Fonts) -> Json {
    let mut out = Map::new();
    out.insert("padding".into(), json!(c.padding));
    out.insert("margin".into(), json!(c.margin));
    if let Some(place) = c.place {
        out.insert("place".into(), json!(place_name(place)));
        out.insert("offset".into(), json!(c.offset));
    }
    let direction = match kind {
        Kind::Row => Some("row"),
        Kind::Scroll { horizontal: true } => Some("row"),
        Kind::Column
        | Kind::Box
        | Kind::Scroll { .. }
        | Kind::Popup { .. }
        | Kind::Panel { .. }
        | Kind::Window { .. } => Some("column"),
        _ => None,
    };
    if direction.is_some() {
        out.insert("gap".into(), json!(c.gap));
    }
    out.insert("radius".into(), json!(c.radius));
    out.insert("text_size".into(), json!(c.text_size));
    out.insert("font_weight".into(), json!(c.font_weight));
    // The family the text is drawn in, when the element sets or inherits a font (M7-13): a scene without `font` has
    // none.
    if let Some(name) = c.font {
        out.insert("font".into(), json!(fonts.family(name)));
    }
    // The system families that draw characters the text's face lacks, in the order of first use (M7-14). Only a text
    // that has some has the key.
    if let Kind::Text { text, .. } = kind {
        let families = fonts.fallbacks(text, c.font, c.font_weight);
        if !families.is_empty() {
            out.insert("font_fallback".into(), json!(families));
        }
    }
    out.insert("opacity".into(), json!(c.opacity));
    if c.translate != [0.0; 2] {
        out.insert("translate".into(), json!([format!("{}px", c.translate[0]), format!("{}px", c.translate[1])]));
    }
    if c.scale != 1.0 {
        out.insert("scale".into(), json!(c.scale));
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
    if matches!(kind, Kind::Text { .. } | Kind::TextField { .. }) {
        out.insert("color".into(), json!(style::hex(c.color)));
    }
    // The colours of a text field's placeholder, cursor and selection, when the program sets them (#254, #255).
    if matches!(kind, Kind::TextField { .. }) {
        if let Some(color) = c.placeholder_color {
            out.insert("placeholder_color".into(), json!(style::hex(color)));
        }
        if let Some(color) = c.cursor_color {
            out.insert("cursor_color".into(), json!(style::hex(color)));
        }
        if let Some(color) = c.selection_color {
            out.insert("selection_color".into(), json!(style::hex(color)));
        }
    }
    // The bar of a scroll (#253): its width and colour, when the program sets them.
    if matches!(kind, Kind::Scroll { .. }) {
        if let Some(width) = c.bar_width {
            out.insert("bar_width".into(), json!(width));
        }
        if let Some(color) = c.bar_color {
            out.insert("bar_color".into(), json!(style::hex(color)));
        }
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
fn named_values(values: &[(Arc<str>, Owned)]) -> Json {
    Json::Object(values.iter().map(|(name, value)| (name.to_string(), scene_value(value, &[]))).collect())
}

/// A prop as the scene shows it: its std/json value, or `true` for a function (an `on_click` that is set, ADR 0023).
fn scene_value(value: &Owned, images: &[paint::Shown]) -> Json {
    if matches!(value.info().ty(), Ty::Fn(..)) {
        return Json::Bool(true);
    }
    // A value that reaches a closure or an opaque object (a regex, bytes) has no JSON form: it is shown by its type,
    // not encoded (the encoder would stop the shell).
    let reach = kachel_ir::reach(value.info().ty());
    if reach.closure || reach.opaque {
        return Json::String(format!("<{}>", value.info().ty()));
    }
    if contains_paint(value.info().ty()) {
        return paint_scene_value(value, images);
    }
    to_json_value(value)
}

/// Whether a value of type `ty` holds a `Paint` (directly, in an array, or in a record field).
fn contains_paint(ty: &Ty) -> bool {
    match ty {
        Ty::Enum { name, .. } => name == "Paint",
        Ty::Array(elem) => contains_paint(elem),
        Ty::Record(fields, _) => fields.iter().any(|(_, field)| contains_paint(field)),
        _ => false,
    }
}

/// A value that holds paints, encoded as the scene shows it (ADR 0079): a `Shader` paint in its scene form, the other
/// paints and the rest of the value as `to_json_value` encodes them.
fn paint_scene_value(value: &Owned, images: &[paint::Shown]) -> Json {
    match value.info().ty() {
        Ty::Enum { name, .. } if name == "Paint" => paint::shader_scene(value)
            .or_else(|| paint::image_scene(value, images))
            .unwrap_or_else(|| to_json_value(value)),
        Ty::Array(_) => Json::Array((0..value.array_len()).map(|i| scene_value(&value.element(i), images)).collect()),
        Ty::Record(fields, _) => Json::Object(
            fields.iter().map(|(label, _)| (label.clone(), scene_value(&value.field(label), images))).collect(),
        ),
        _ => to_json_value(value),
    }
}

/// The result of rendering one component: the PNG bytes, the scene JSON, and the panics that replaced a component by an
/// error node (the program still rendered, ADR 0023).
pub struct Rendered {
    pub png: Vec<u8>,
    pub scene: Json,
    pub panics: Vec<Panic>,
}

/// A `--state` value to set before the render (SPEC 10.2): the path of the instance, the name of the state, and the
/// JSON.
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

/// How a render looks and runs: the scale and background of the surface, the time it is rendered at (`at`, the fake
/// time
/// after the start, ADR 0067) and whether the animations are run until they settle (`settle`). Without `at` nor
/// `settle`
/// the render is the snapshot of the tree as it is. The runtime (the clock, the fake niri service, the evaluator) is
/// given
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
/// in order, on a surface of `width` x `height` logical pixels, with `options`. The runtime is built by `runtime` from
/// the
/// program, so that the caller chooses the evaluator and its output (ADR 0049). A panic of the program's own
/// initialisation
/// is returned as it is; a panic inside a component is reported in `Rendered::panics`. `instance` is the instance of
/// `component` of a monomorphized program (70-D), `None` on the interpreter.
#[allow(clippy::too_many_arguments)]
pub fn render<'a>(
    program: &'a Program,
    component: &Component,
    instance: Option<usize>,
    given: Vec<(Arc<str>, Option<Owned>)>,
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
    let mut facts = Facts::default();
    if at.is_some() || settle {
        let mut motion = motion::Motion::new(reduced);
        let size = (width, height);
        let end = tree.runtime().clock_ms() + at.unwrap_or(0);
        // The first frame is the start: its values are first sights, which animate nothing. Each later frame gets
        // the tree of the frame before.
        root = frame_at(&mut tree, &mut motion, &mut fs, &mut measure, size, None, &mut facts, &mut panics);
        // The frames of the timers due before `end`, each at its own time.
        while let Some(due) = tree.runtime().next_due().filter(|due| *due <= end) {
            advance_to(&mut tree, due, &mut panics)?;
            root = frame_at(&mut tree, &mut motion, &mut fs, &mut measure, size, Some(&root), &mut facts, &mut panics);
        }
        advance_to(&mut tree, end, &mut panics)?;
        root = frame_at(&mut tree, &mut motion, &mut fs, &mut measure, size, Some(&root), &mut facts, &mut panics);
        // `settle`: frames of `FRAME_MS` until no animation runs, or E0032 after `SETTLE_LIMIT_MS`.
        while settle && motion.is_animating() {
            if tree.runtime().clock_ms() - end >= SETTLE_LIMIT_MS {
                return Err(RenderError::Settle);
            }
            let next = tree.runtime().clock_ms() + motion::FRAME_MS;
            advance_to(&mut tree, next, &mut panics)?;
            root = frame_at(&mut tree, &mut motion, &mut fs, &mut measure, size, Some(&root), &mut facts, &mut panics);
        }
    } else {
        let (snapshot, snapshot_facts) = tree.snapshot();
        root = snapshot;
        facts = snapshot_facts;
        layout(
            &mut root,
            (width as f32, height as f32, scale),
            &mut fs,
            &mut measure,
            &Laid::default(),
            &Offsets::new(),
            None,
        );
        // A still picture places its fields too (ADR 0101, point 4), so a secret field paints its dots (ADR 0119).
        field::place(&mut root, &field::Fields::new(), None, &mut fs);
    }
    panics.splice(0..0, std::mem::take(&mut tree.panics));
    let Some(mut painter) = Painter::new(&mut fs, width, height, scale, background) else {
        return Err(RenderError::Renderer(kachel_render::RenderError::EmptyFrame { width, height, scale }));
    };
    paint(&root, &mut painter);
    let frame = kachel_render::render(&painter.finish(), &mut fs).map_err(RenderError::Renderer)?;
    let png = frame.encode_png().expect("a PNG of the surface");
    let mut scene = scene(&root, &facts, width, height, scale);
    mark_reduced_motion(&mut scene, reduced);
    Ok(Rendered { png, scene, panics })
}

/// The time a render's motion is settled to, after which E0032 is reported (ADR 0067), in ms of fake time.
pub(crate) const SETTLE_LIMIT_MS: i64 = 60_000;

/// The frame of a render at the clock's time: the tree settled and snapshotted, laid out, and its animations stepped to
/// the time (ADR 0067). `last` is the tree of the frame before, `None` for the first one. The panics of the
/// callbacks that ran are kept in `panics`.
fn frame_at(
    tree: &mut Tree<'_, '_>,
    motion: &mut motion::Motion,
    fs: &mut FontSystem,
    measure: &mut Measure,
    (width, height): (u32, u32),
    last: Option<&Node>,
    facts: &mut Facts,
    panics: &mut Vec<Panic>,
) -> Node {
    tree.settle();
    panics.extend(tree.runtime().take_panics());
    let (mut root, frame_facts) = tree.snapshot();
    facts.merge(frame_facts, 0);
    let now = tree.runtime().frame_time_ms();
    // The layout of the motion is not kept (the frame is laid out again by the surface), so its scale is not part of
    // it.
    layout(
        &mut root,
        (width as f32, height as f32, 1.0),
        fs,
        measure,
        &Laid::default(),
        &Offsets::new(),
        Some((motion, last, now)),
    );
    // The motion adds the ghosts of the nodes that leave: their facts are the last ones they had, and the facts of the
    // nodes
    // that are gone from the frame go.
    let mut idents = HashSet::new();
    identities(&root, &mut idents);
    facts.retain(|ident| idents.contains(ident));
    root
}

/// The identities of `node` and of the nodes below it.
pub(crate) fn identities(node: &Node, out: &mut HashSet<Arc<str>>) {
    out.insert(Arc::clone(&node.ident));
    for child in &node.children {
        identities(child, out);
    }
}

/// Moves the clock of a render to `time` (fake time, ms), running the callbacks due on the way (E0014 on a real clock).
fn advance_to(tree: &mut Tree<'_, '_>, time: i64, panics: &mut Vec<Panic>) -> Result<(), RenderError> {
    let delta = time - tree.runtime().clock_ms();
    tree.runtime().advance(delta).map_err(RenderError::Clock)?;
    panics.extend(tree.runtime().take_panics());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kachel_sema::elements::element_props;
    use kachel_sema::ElementRef;

    /// The render tree and its motion can move to another thread: they hold no program value, so the facts of a surface
    /// are
    /// what keeps the program's side (ADR 0078).
    #[test]
    fn the_render_tree_is_send() {
        fn send<T: Send>() {}
        send::<Node>();
        send::<motion::Motion>();
        send::<render_tree::RenderTree>();
    }

    #[test]
    fn builtin_labels_are_element_props() {
        let cases: [(ElementRef, &[&str]); 3] =
            [(ElementRef::Text, TEXT_LABELS), (ElementRef::Panel, PANEL_LABELS), (ElementRef::Window, WINDOW_LABELS)];
        for (element, labels) in cases {
            let names: Vec<&str> = element_props(element).iter().map(|spec| spec.name).collect();
            for label in labels {
                assert!(names.contains(label), "{element:?} reads `{label}`, which its props table lacks");
            }
        }
    }
}

/// The bar of a `Scroll` (ADR 0100, #253): its place and length from the extent of the box.
#[cfg(test)]
mod scroll_bar_tests {
    use super::*;

    const BOX: Bounds = Bounds { x: 10.0, y: 20.0, w: 100.0, h: 200.0 };

    fn scroll(offset: f32, visible: f32, content: f32) -> Scrolled {
        Scrolled { offset, visible, content }
    }

    /// The bar at the start, the middle and the end of a vertical box: the track is the box less 2 px at each end, the
    /// thumb is `visible / content` of it, and its place moves with the offset.
    #[test]
    fn a_vertical_bar_sits_at_the_start_the_middle_and_the_end() {
        let start = bar_rect(BOX, scroll(0.0, 200.0, 400.0), false, 4.0);
        assert_eq!(start, Some(Bounds { x: 104.0, y: 22.0, w: 4.0, h: 98.0 }));
        let middle = bar_rect(BOX, scroll(100.0, 200.0, 400.0), false, 4.0);
        assert_eq!(middle, Some(Bounds { x: 104.0, y: 71.0, w: 4.0, h: 98.0 }));
        let end = bar_rect(BOX, scroll(200.0, 200.0, 400.0), false, 4.0);
        assert_eq!(end, Some(Bounds { x: 104.0, y: 120.0, w: 4.0, h: 98.0 }));
    }

    /// The thumb is at least 24 px long, and its end stops at the end of the track when the offset is the largest.
    #[test]
    fn the_thumb_is_at_least_24_px_long() {
        let end = bar_rect(BOX, scroll(1800.0, 200.0, 2000.0), false, 4.0);
        assert_eq!(end, Some(Bounds { x: 104.0, y: 194.0, w: 4.0, h: 24.0 }));
    }

    /// A horizontal bar lies along the bottom edge, with the track along the width.
    #[test]
    fn a_horizontal_bar_lies_along_the_bottom_edge() {
        let start = bar_rect(BOX, scroll(0.0, 100.0, 200.0), true, 4.0);
        assert_eq!(start, Some(Bounds { x: 12.0, y: 214.0, w: 48.0, h: 4.0 }));
    }

    /// The bar's width is `bar_width`: a wider bar sits further in from the edge.
    #[test]
    fn the_width_of_the_bar_is_bar_width() {
        let wide = bar_rect(BOX, scroll(0.0, 200.0, 400.0), false, 8.0);
        assert_eq!(wide, Some(Bounds { x: 100.0, y: 22.0, w: 8.0, h: 98.0 }));
    }

    /// Nothing to scroll (content not more than the box by 0.5 px), a bar of width 0 and a box too small for a track
    /// give no bar.
    #[test]
    fn there_is_no_bar_without_something_to_scroll_or_with_bar_width_0() {
        assert_eq!(bar_rect(BOX, scroll(0.0, 200.0, 200.0), false, 4.0), None);
        assert_eq!(bar_rect(BOX, scroll(0.0, 200.0, 200.5), false, 4.0), None);
        assert_eq!(bar_rect(BOX, scroll(0.0, 200.0, 400.0), false, 0.0), None);
        assert_eq!(bar_rect(BOX, scroll(0.0, 3.0, 400.0), false, 4.0), None);
    }
}

#[cfg(test)]
mod field_state_tests {
    use super::*;

    /// A new `TextField` has the state `cursor` 0 and offset 0; the other kinds have no state (ADR 0101, #254).
    #[test]
    fn a_text_field_starts_with_its_state_and_other_kinds_have_none() {
        let data = |kind| NodeData { kind, look: Look::default(), id: None, handlers: Handlers::default() };
        let field = Node::new(
            Arc::from("0"),
            Arc::new(data(Kind::TextField {
                text: String::new(),
                placeholder: String::new(),
                autofocus: false,
                secret: false,
            })),
            Vec::new(),
        );
        assert_eq!(field.field, Some(Field::of("")));
        let text = Node::new(Arc::from("0"), Arc::new(data(Kind::Text { text: String::new() })), Vec::new());
        assert_eq!(text.field, None);
    }
}
