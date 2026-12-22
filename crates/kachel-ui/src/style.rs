//! The computed values of an element (ADR 0033, ADR 0076): from its properties, its active blocks (`hover`, `pressed`,
//! `starting`, `exiting`) and the text values it inherits from its parent (color, text size and font weight). The start
//! values are the defaults of the CSS-like model: nothing is padded, margined, colored or sized. Layout and paint use
//! them, and the scene JSON shows them.

use std::borrow::Cow;
use std::rc::Rc;

use kachel_ir::{Owned, Ty};

use crate::{Align, Kind, Node};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModifierKind {
    Hover,
    Pressed,
    /// The values an element glides from when it appears (#112): applied only in the fold of a first frame (`State::starting`).
    Starting,
    /// The values an element glides to while it leaves (#112): applied only in the fold of a ghost (`State::exiting`).
    Exiting,
}

/// The interaction state of a node that the modifiers read (the surface session, not program state).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct State {
    pub hovered: bool,
    pub pressed: bool,
    /// The first frame of a node that appears: its `starting` values are folded in (#112, ADR 0069).
    pub starting: bool,
    /// A ghost that leaves: its `exiting` values are folded in (#112, ADR 0069).
    pub exiting: bool,
}

/// Where a child of a `Box` is placed out of the flow (M6-02, `place`): one of nine places of the Box's content box, in the
/// order of the prelude's `Position`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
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

/// The main-axis alignment of a flex container (`s.justify_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Justify {
    Start,
    Center,
    End,
    Between,
}

/// The easing curve of a transition (`s.ease_out`). `Default` is the curve of Tailwind v4 (`cubic-bezier(0.4, 0, 0.2, 1)`),
/// the one a transition has when no `ease_*` is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Easing {
    Default,
    Linear,
    In,
    Out,
    InOut,
}

impl Easing {
    /// The name the scene shows.
    pub fn name(self) -> &'static str {
        match self {
            Easing::Default => "default",
            Easing::Linear => "linear",
            Easing::In => "ease_in",
            Easing::Out => "ease_out",
            Easing::InOut => "ease_in_out",
        }
    }

    /// The control points `[x1, y1, x2, y2]` of the cubic bezier of the curve, or `None` for a linear curve.
    pub fn bezier(self) -> Option<[f32; 4]> {
        match self {
            Easing::Default | Easing::InOut => Some([0.4, 0.0, 0.2, 1.0]),
            Easing::In => Some([0.4, 0.0, 1.0, 1.0]),
            Easing::Out => Some([0.0, 0.0, 0.2, 1.0]),
            Easing::Linear => None,
        }
    }
}

/// The transition of an element (ADR 0067): the groups of properties that animate when they change (a bit set; bit 1 is
/// the colours), the duration in milliseconds and the easing. Not inherited; paint only.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transition {
    pub groups: u32,
    pub duration_ms: i64,
    pub easing: Easing,
    /// The delay before the transition starts, in milliseconds (`s.delay_100`); 0 when none is written.
    pub delay_ms: i64,
}

/// One layer of a box shadow (ADR 0070): its offset `x` and `y`, its blur radius and spread in logical pixels, and its
/// colour (straight RGBA). Paint only, and not inherited.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShadowLayer {
    pub x: f32,
    pub y: f32,
    pub blur: f32,
    pub spread: f32,
    pub color: [u8; 4],
}

/// The layers of a box shadow, the first on top (CSS order). A shadow has one or two layers: `layers[..count]` are its
/// layers, the rest is unused.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShadowSpec {
    pub layers: [ShadowLayer; 2],
    pub count: usize,
}

impl ShadowSpec {
    /// The layers of the shadow, the first on top.
    pub fn list(&self) -> &[ShadowLayer] {
        &self.layers[..self.count]
    }
}

/// A linear gradient of the background (ADR 0070): its direction (`bg_linear_to_*`, see `direction_name`), its colour
/// stops at 0%, 50% (only when `via` is written) and 100%. A missing stop is transparent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gradient {
    pub direction: u8,
    pub from: [u8; 4],
    pub via: Option<[u8; 4]>,
    pub to: [u8; 4],
}

/// The name of a gradient direction as the scene shows it (`to_r` for `bg_linear_to_r`).
pub fn direction_name(direction: u8) -> &'static str {
    const NAMES: [&str; 8] = ["to_t", "to_tr", "to_r", "to_br", "to_b", "to_bl", "to_l", "to_tl"];
    NAMES[usize::from(direction % 8)]
}

/// The transition of an element that writes none: no group, 150ms, the default curve.
const NO_TRANSITION: Transition = Transition { groups: 0, duration_ms: 150, easing: Easing::Default, delay_ms: 0 };

/// The computed values of an element with no style: nothing is padded, margined or colored, and it is not sized. The
/// flex factors are the defaults of taffy (no grow, shrink 1), which is what an element without a style gets.
pub const NONE: Computed = Computed {
    padding: [0.0; 4],
    margin: [0.0; 4],
    gap: 0.0,
    background: [0; 4],
    color: DEFAULT_COLOR,
    justify: Justify::Start,
    items: Align::Start,
    align_self: None,
    wrap: false,
    grow: 0.0,
    shrink: 1.0,
    width: None,
    height: None,
    min_width: None,
    min_height: None,
    max_width: None,
    max_height: None,
    border: [0.0; 4],
    border_color: None,
    radius: 0.0,
    text_size: DEFAULT_TEXT_SIZE,
    font_weight: DEFAULT_FONT_WEIGHT,
    opacity: 1.0,
    translate: [0.0; 2],
    scale: 1.0,
    transition: NO_TRANSITION,
    shadow: None,
    gradient: None,
    place: None,
    offset: [0.0; 2],
};

/// The values an element has when neither it nor an ancestor sets them (the root defaults of the inherited fields): white
/// text, 14px, weight 400.
const DEFAULT_COLOR: [u8; 4] = [0xff, 0xff, 0xff, 0xff];
const DEFAULT_TEXT_SIZE: f32 = 14.0;
const DEFAULT_FONT_WEIGHT: i64 = 400;

/// The computed values of an element: the padding and the margin as `[top, right, bottom, left]`, the gap between the
/// children, the background and the text color (RGBA), the main-axis `justify` and cross-axis `items` of a flex
/// container, the `grow` and `shrink` factors of a child, and the sizes. The lengths are logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Computed {
    pub padding: [f32; 4],
    pub margin: [f32; 4],
    pub gap: f32,
    pub background: [u8; 4],
    pub color: [u8; 4],
    pub justify: Justify,
    pub items: Align,
    /// The cross-axis alignment of this child on its own (`self_*`); `None` is auto, the container's `items` (M5-07).
    pub align_self: Option<Align>,
    /// Whether a flex container breaks its children onto a new line (`flex_wrap`); not inherited (M5-07).
    pub wrap: bool,
    pub grow: f32,
    pub shrink: f32,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub min_width: Option<f32>,
    pub min_height: Option<f32>,
    pub max_width: Option<f32>,
    pub max_height: Option<f32>,
    /// The border widths as `[top, right, bottom, left]`, in logical pixels (taffy's border, painted over the background).
    pub border: [f32; 4],
    /// The color of the border; `None` is the text color of the element (`currentColor`).
    pub border_color: Option<[u8; 4]>,
    /// The corner radius, in logical pixels.
    pub radius: f32,
    /// The font size of the text, in logical pixels.
    pub text_size: f32,
    /// The font weight of the text: from 600 the bold face.
    pub font_weight: i64,
    /// The opacity of the element and everything it paints, from 0 to 1.
    pub opacity: f32,
    /// The translate of the element as `[x, y]` in logical pixels, applied after the scale (`s.translate_x(2)`). Paint
    /// only, and not inherited: the layout does not move, the painted box does (ADR 0033, the M5 amendment).
    pub translate: [f32; 2],
    /// The scale of the element, about its own centre: 1 is as laid out. Paint only, and not inherited.
    pub scale: f32,
    /// The transition of the colours and their duration and easing (ADR 0067). Paint only, and not inherited.
    pub transition: Transition,
    /// The box shadow (ADR 0070): its layers, the first on top. `None` for `shadow_none` or when none is written. Paint only.
    pub shadow: Option<ShadowSpec>,
    /// The linear gradient that replaces the background (ADR 0070). `None` when no `bg_linear_*` is written. Paint only.
    pub gradient: Option<Gradient>,
    /// Where a child of a `Box` is placed out of the flow (M6-02, `place`, `x`, `y`); `None` when it is in the flow.
    pub place: Option<Place>,
    /// The `x` and `y` of a placed child, in logical pixels.
    pub offset: [f32; 2],
}

impl Computed {
    /// Whether `self` and `other` lay out the same (ADR 0064): every layout field is equal. The paint fields (`background`,
    /// `color`, `border_color`, `radius`, `opacity`, `translate`, `scale`) do not change the layout, so two values that differ only in them give
    /// the same boxes. The destructuring names every field, so a new field does not compile until it is classified here.
    pub fn layout_eq(&self, other: &Computed) -> bool {
        let Computed {
            padding,
            margin,
            gap,
            justify,
            items,
            align_self,
            wrap,
            grow,
            shrink,
            width,
            height,
            min_width,
            min_height,
            max_width,
            max_height,
            border,
            text_size,
            font_weight,
            place,
            offset,
            background: _,
            color: _,
            border_color: _,
            radius: _,
            opacity: _,
            translate: _,
            scale: _,
            transition: _,
            shadow: _,
            gradient: _,
        } = self;
        *padding == other.padding
            && *margin == other.margin
            && *gap == other.gap
            && *justify == other.justify
            && *items == other.items
            && *align_self == other.align_self
            && *wrap == other.wrap
            && *grow == other.grow
            && *shrink == other.shrink
            && *width == other.width
            && *height == other.height
            && *min_width == other.min_width
            && *min_height == other.min_height
            && *max_width == other.max_width
            && *max_height == other.max_height
            && *border == other.border
            && *text_size == other.text_size
            && *font_weight == other.font_weight
            && *place == other.place
            && *offset == other.offset
    }
}

/// An inherited value and whether it was set by an element (its own or one it inherited). A value that no element sets is
/// the root default, which is not listed as inherited.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Passed<T> {
    pub value: T,
    /// Whether it was set by a named property (its own or one it inherited).
    pub set: bool,
}

/// The values a parent passes to its children (ADR 0033, point 8): the text color, text size and font weight. A child
/// takes each one it does not write itself: the parent's computed value, or the root default when nothing sets it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Inherit {
    pub color: Passed<[u8; 4]>,
    pub text_size: Passed<f32>,
    pub font_weight: Passed<i64>,
}

impl Default for Inherit {
    /// The root defaults, which no element sets.
    fn default() -> Self {
        Inherit {
            color: Passed { value: DEFAULT_COLOR, set: false },
            text_size: Passed { value: DEFAULT_TEXT_SIZE, set: false },
            font_weight: Passed { value: DEFAULT_FONT_WEIGHT, set: false },
        }
    }
}

/// The folded style of one element: its computed values, the names of the values it inherited from its parent
/// (`inherited`, in the order color, text size, font weight), and the values its children may inherit.
#[derive(Debug, Clone, PartialEq)]
pub struct Folded {
    pub computed: Computed,
    pub inherited: Vec<&'static str>,
    pub inherit: Inherit,
}

/// The text values an element sets itself (M6, ADR 0076): `color`, `size` and `weight` are set by named properties.
#[derive(Debug, Clone, Copy, Default)]
pub struct OwnText {
    pub color: bool,
    pub size: bool,
    pub weight: bool,
}

/// Folds the computed values of an element: `start`, with the text values that the element does not set taken from
/// `parent` (ADR 0033, point 8). A taken value is listed as inherited when the parent set it.
pub fn fold(start: Computed, parent: Inherit, own: OwnText) -> Folded {
    let mut computed = start;
    let mut inherited = Vec::new();
    if !own.color {
        computed.color = parent.color.value;
        if parent.color.set {
            inherited.push("color");
        }
    }
    if !own.size {
        computed.text_size = parent.text_size.value;
        if parent.text_size.set {
            inherited.push("text_size");
        }
    }
    if !own.weight {
        computed.font_weight = parent.font_weight.value;
        if parent.font_weight.set {
            inherited.push("font_weight");
        }
    }
    let passes = |own: bool, name: &'static str| own || inherited.contains(&name);
    let inherit = Inherit {
        color: Passed { value: computed.color, set: passes(own.color, "color") },
        text_size: Passed { value: computed.text_size, set: passes(own.size, "text_size") },
        font_weight: Passed { value: computed.font_weight, set: passes(own.weight, "font_weight") },
    };
    Folded { computed, inherited, inherit }
}

/// The text values a node sets with named properties (M6, ADR 0076): they count as set, so the parent's values do not
/// replace them and the children inherit them.
fn own_text(props: &[(Rc<str>, Owned)]) -> OwnText {
    OwnText {
        color: crate::prop(props, "color").is_some(),
        size: crate::prop(props, "size").is_some(),
        weight: crate::prop(props, "weight").is_some(),
    }
}

/// Whether the node has a modifier block of `kind` (any kind for `None`): a node that has one can change its look when
/// its state changes (ADR 0033, point 5). A `hover`, `pressed`, `starting` or `exiting` block (M6, ADR 0076) is one.
pub fn node_has_modifier(node: &Node, kind: Option<ModifierKind>) -> bool {
    let block = |label: &str, block_kind: ModifierKind| {
        node.props.iter().any(|(l, _)| &**l == label) && kind.is_none_or(|k| k == block_kind)
    };
    block("hover", ModifierKind::Hover)
        || block("pressed", ModifierKind::Pressed)
        || block("starting", ModifierKind::Starting)
        || block("exiting", ModifierKind::Exiting)
}

/// The props of a node in `state` (M6, ADR 0076): its own props with the fields of its `hover` block laid over them while
/// it is hovered, then those of its `pressed` block while it is pressed, then those of its `starting` block while it is
/// starting, then those of its `exiting` block while it exits; later wins. A node without an active block borrows its props.
pub fn effective_props(props: &[(Rc<str>, Owned)], state: State) -> Cow<'_, [(Rc<str>, Owned)]> {
    let mut laid: Option<Vec<(Rc<str>, Owned)>> = None;
    for (label, active) in
        [("hover", state.hovered), ("pressed", state.pressed), ("starting", state.starting), ("exiting", state.exiting)]
    {
        if !active {
            continue;
        }
        let Some((_, block)) = props.iter().find(|(l, _)| &**l == label) else { continue };
        let Ty::Record(fields, _) = block.info().ty() else { continue };
        let list = laid.get_or_insert_with(|| props.to_vec());
        for (name, _) in fields {
            let value = block.field(name);
            match list.iter().position(|(l, _)| &**l == name.as_str()) {
                Some(i) => list[i].1 = value,
                None => list.push((name.as_str().into(), value)),
            }
        }
    }
    match laid {
        Some(list) => Cow::Owned(list),
        None => Cow::Borrowed(props),
    }
}

/// The four sides `[top, right, bottom, left]` of a spacing property `base` (`padding` or `margin`, M6, ADR 0076): a side
/// (`padding_left`) wins over its axis (`padding_x`), which wins over the base (`padding`), whatever the order they are
/// written in. A side that none of them sets is 0.
fn sides(props: &[(Rc<str>, Owned)], base: &str) -> [f32; 4] {
    let get = |name: String| crate::opt_length(props, &name);
    let axis_x = get(format!("{base}_x"));
    let axis_y = get(format!("{base}_y"));
    let all = get(base.to_string());
    let side = |name: &str, axis: Option<f32>| get(format!("{base}_{name}")).or(axis).or(all).unwrap_or(0.0);
    [side("top", axis_y), side("right", axis_x), side("bottom", axis_y), side("left", axis_x)]
}

/// A `Color` prop as its RGBA bytes, if the element has it (M6-03).
fn opt_color(props: &[(Rc<str>, Owned)], label: &str) -> Option<[u8; 4]> {
    crate::prop(props, label)
        .and_then(|value| matches!(value.info().ty(), Ty::Color).then(|| (value.words()[0] as u32).to_le_bytes()))
}

/// The tag of an enum prop of the prelude (`Align`, the order of its variants), if the element has it.
fn enum_tag(props: &[(Rc<str>, Owned)], label: &str) -> Option<u64> {
    crate::prop(props, label).map(Owned::tag)
}

/// An `int` prop, if the element has it.
fn opt_int(props: &[(Rc<str>, Owned)], label: &str) -> Option<i64> {
    crate::prop(props, label).and_then(|value| matches!(value.info().ty(), Ty::Int).then(|| value.words()[0] as i64))
}

/// The value of a `float` prop (`opacity`, `scale`, M6), or `None` when it is not written.
fn opt_float(props: &[(Rc<str>, Owned)], label: &str) -> Option<f32> {
    crate::prop(props, label)
        .and_then(|value| matches!(value.info().ty(), Ty::Float).then(|| f64::from_bits(value.words()[0]) as f32))
}

/// The cross axis of an `align` or `align_self` tag of the prelude's `Align`: `Stretch` stretches, and `Between`, which
/// spreads items along the main axis only, acts as `Start`, as in CSS.
fn cross_align(tag: u64) -> Align {
    match tag {
        1 => Align::Center,
        2 => Align::End,
        3 => Align::Stretch,
        _ => Align::Start,
    }
}

/// The place of a `place` tag of the prelude's `Position`, in its order (`TopLeft` is 0, `BottomRight` is 8).
fn place_of(tag: u64) -> Place {
    match tag {
        1 => Place::TopCenter,
        2 => Place::TopRight,
        3 => Place::MiddleLeft,
        4 => Place::Middle,
        5 => Place::MiddleRight,
        6 => Place::BottomLeft,
        7 => Place::BottomCenter,
        8 => Place::BottomRight,
        _ => Place::TopLeft,
    }
}

/// The main axis of a `justify` tag of the prelude's `Align`: `Between` spreads the items, and `Stretch` acts as `Start`,
/// as in CSS (`justify-content: stretch` packs the items at the start).
fn justify_of(tag: u64) -> Justify {
    match tag {
        1 => Justify::Center,
        2 => Justify::End,
        4 => Justify::Between,
        _ => Justify::Start,
    }
}

/// The start values of an element, from its properties: nothing is padded, margined, backgrounded or
/// rounded, the flex factors are the defaults of taffy (grow 0, shrink 1), the sizes are the `width` and `height` props,
/// and the inherited values are the root defaults (the parent's values are folded in later). A `Row` centers its children
/// across its cross axis, the other elements start them. The named props `padding` (all four sides) and `radius` (M6,
/// ADR 0076) start the values they name; an absent prop leaves the start as it was.
fn start(kind: &Kind, props: &[(Rc<str>, Owned)]) -> Option<Computed> {
    let items = match kind {
        Kind::Row => Align::Center,
        Kind::Component { .. } | Kind::Error { .. } => return None,
        _ => Align::Start,
    };
    // A popup's `align` is its placement next to its parent, not its items (ADR 0076, "Surfaces"): its items keep the default.
    let items = match enum_tag(props, "align") {
        Some(tag) if !matches!(kind, Kind::Popup { .. }) => cross_align(tag),
        _ => items,
    };
    Some(Computed {
        padding: sides(props, "padding").map(|v| v.max(0.0)),
        // A panel's `margin` is its distance to the edges of its output, not a spacing around it (ADR 0076, "Surfaces").
        margin: if matches!(kind, Kind::Panel { .. }) { [0.0; 4] } else { sides(props, "margin") },
        gap: crate::opt_length(props, "gap").unwrap_or(0.0).max(0.0),
        background: [0; 4],
        color: opt_color(props, "color").unwrap_or(DEFAULT_COLOR),
        justify: enum_tag(props, "justify").map_or(Justify::Start, justify_of),
        items,
        align_self: enum_tag(props, "align_self").map(cross_align),
        wrap: crate::bool_prop(props, "wrap"),
        grow: opt_int(props, "grow").map_or(0.0, |grow| grow.max(0) as f32),
        shrink: opt_int(props, "shrink").map_or(1.0, |shrink| shrink.max(0) as f32),
        width: crate::opt_length(props, "width"),
        height: crate::opt_length(props, "height"),
        min_width: crate::opt_length(props, "min_width"),
        min_height: crate::opt_length(props, "min_height"),
        max_width: crate::opt_length(props, "max_width"),
        max_height: crate::opt_length(props, "max_height"),
        border: [0.0; 4],
        border_color: None,
        radius: crate::opt_length(props, "radius").unwrap_or(0.0),
        text_size: crate::opt_length(props, "size").map_or(DEFAULT_TEXT_SIZE, |size| size.max(0.0)),
        font_weight: opt_int(props, "weight").map_or(DEFAULT_FONT_WEIGHT, |weight| weight.clamp(1, 1000)),
        opacity: opt_float(props, "opacity").map_or(1.0, |o| o.clamp(0.0, 1.0)),
        translate: [
            crate::opt_length(props, "translate_x").unwrap_or(0.0),
            crate::opt_length(props, "translate_y").unwrap_or(0.0),
        ],
        scale: opt_float(props, "scale").map_or(1.0, |s| s.max(0.0)),
        transition: NO_TRANSITION,
        shadow: None,
        gradient: None,
        place: match enum_tag(props, "place") {
            Some(tag) => Some(place_of(tag)),
            // `x` or `y` alone place the child at the top left (M6-02).
            None if crate::opt_length(props, "x").is_some() || crate::opt_length(props, "y").is_some() => {
                Some(Place::TopLeft)
            }
            None => None,
        },
        offset: [crate::opt_length(props, "x").unwrap_or(0.0), crate::opt_length(props, "y").unwrap_or(0.0)],
    })
}

/// The folded style of a built-in element under `parent`, or `None` for a component and an error node, which have none.
pub fn of(node: &Node, parent: Inherit) -> Option<Folded> {
    let state = State { hovered: node.hovered, pressed: node.pressed, starting: false, exiting: false };
    of_state(node, parent, state)
}

/// The folded style of a built-in element under `parent` in `state` (#112): `of` with a state that is not the node's own,
/// as the motion folds the values a node glides from and to.
pub fn of_state(node: &Node, parent: Inherit, state: State) -> Option<Folded> {
    let props = effective_props(&node.props, state);
    let start = start(&node.kind, &props)?;
    Some(fold(start, parent, own_text(&props)))
}

/// The `#rrggbbaa` text of a color.
pub fn hex(color: [u8; 4]) -> String {
    let [r, g, b, a] = color;
    format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A child takes the color, text size and weight its parent sets, and lists the ones it takes as inherited. Its own
    /// color wins over the parent's.
    #[test]
    fn children_inherit_color_text_size_and_weight() {
        let set = Computed { color: [1, 2, 3, 4], text_size: 14.0, ..NONE };
        let parent = fold(set, Inherit::default(), OwnText { color: true, size: true, weight: false });
        assert_eq!(parent.inherited, Vec::<&str>::new());
        assert_eq!(parent.inherit.color, Passed { value: [1, 2, 3, 4], set: true });
        assert_eq!(parent.inherit.text_size, Passed { value: 14.0, set: true });
        assert_eq!(parent.inherit.font_weight, Passed { value: 400, set: false }, "the parent sets no weight");
        let child = fold(NONE, parent.inherit, OwnText::default());
        assert_eq!(child.computed.color, [1, 2, 3, 4]);
        assert_eq!(child.computed.text_size, 14.0);
        assert_eq!(child.inherited, vec!["color", "text_size"]);
        assert_eq!(
            child.inherit.font_weight,
            Passed { value: 400, set: false },
            "a child without a weight passes none on"
        );
        let own = fold(
            Computed { color: [5, 6, 7, 8], ..NONE },
            parent.inherit,
            OwnText { color: true, ..OwnText::default() },
        );
        assert_eq!(own.computed.color, [5, 6, 7, 8]);
        assert_eq!(own.inherited, vec!["text_size"]);
    }

    /// A root default is passed on as the parent's computed value, but it is not listed as inherited: no element sets it.
    #[test]
    fn a_root_default_is_passed_on_but_not_listed_as_inherited() {
        let parent = fold(NONE, Inherit::default(), OwnText::default());
        assert_eq!(parent.inherit, Inherit::default());
        let child = fold(NONE, parent.inherit, OwnText::default());
        assert_eq!(child.computed.color, [0xff, 0xff, 0xff, 0xff]);
        assert_eq!(child.computed.text_size, 14.0);
        assert!(child.inherited.is_empty());
    }

    /// A value inherited from a grandparent is passed on by the parent, and listed as inherited there too.
    #[test]
    fn inherited_values_pass_on_down_the_tree() {
        let top = fold(
            Computed { font_weight: 700, ..NONE },
            Inherit::default(),
            OwnText { weight: true, ..OwnText::default() },
        );
        let middle = fold(NONE, top.inherit, OwnText::default());
        assert_eq!(middle.inherited, vec!["font_weight"]);
        let bottom = fold(NONE, middle.inherit, OwnText::default());
        assert_eq!(bottom.computed.font_weight, 700);
        assert_eq!(bottom.inherited, vec!["font_weight"]);
    }

    /// A named color is set and inherited like a color that an element writes.
    #[test]
    fn a_named_color_is_written_and_inherited() {
        let start = Computed { color: [1, 2, 3, 4], ..NONE };
        let parent = fold(start, Inherit::default(), OwnText { color: true, ..OwnText::default() });
        assert_eq!(parent.inherit.color, Passed { value: [1, 2, 3, 4], set: true });
        let child = fold(NONE, parent.inherit, OwnText::default());
        assert_eq!(child.computed.color, [1, 2, 3, 4]);
        assert_eq!(child.inherited, vec!["color"]);
    }

    /// Every computed field, with a change of it from `NONE` (the field alone differs), and whether it is a layout field
    /// (ADR 0064). The table lists the 23 fields of `Computed`; `layout_eq` names each one, so a new field is classified there.
    #[test]
    fn layout_eq_tells_layout_fields_from_paint_fields_for_every_field() {
        type Change = fn(&mut Computed);
        let table: [(&str, Change, bool); 29] = [
            ("padding", |c| c.padding[2] = 3.0, true),
            ("margin", |c| c.margin[1] = 3.0, true),
            ("gap", |c| c.gap = 3.0, true),
            ("background", |c| c.background = [1, 2, 3, 4], false),
            ("color", |c| c.color = [1, 2, 3, 4], false),
            ("justify", |c| c.justify = Justify::End, true),
            ("items", |c| c.items = Align::End, true),
            ("align_self", |c| c.align_self = Some(Align::Start), true),
            ("wrap", |c| c.wrap = true, true),
            ("grow", |c| c.grow = 2.0, true),
            ("shrink", |c| c.shrink = 0.0, true),
            ("width", |c| c.width = Some(30.0), true),
            ("height", |c| c.height = Some(30.0), true),
            ("min_width", |c| c.min_width = Some(30.0), true),
            ("min_height", |c| c.min_height = Some(30.0), true),
            ("max_width", |c| c.max_width = Some(30.0), true),
            ("max_height", |c| c.max_height = Some(30.0), true),
            ("border", |c| c.border[0] = 1.0, true),
            ("border_color", |c| c.border_color = Some([1, 2, 3, 4]), false),
            ("radius", |c| c.radius = 4.0, false),
            ("text_size", |c| c.text_size = 20.0, true),
            ("font_weight", |c| c.font_weight = 700, true),
            (
                "shadow",
                |c| {
                    c.shadow = Some(ShadowSpec {
                        layers: [
                            ShadowLayer { x: 0.0, y: 1.0, blur: 3.0, spread: 0.0, color: [0, 0, 0, 26] },
                            ShadowLayer { x: 0.0, y: 1.0, blur: 2.0, spread: -1.0, color: [0, 0, 0, 26] },
                        ],
                        count: 2,
                    })
                },
                false,
            ),
            ("gradient", |c| c.gradient = Some(Gradient { direction: 2, from: [1; 4], via: None, to: [2; 4] }), false),
            ("opacity", |c| c.opacity = 0.5, false),
            ("translate", |c| c.translate = [3.0, 0.0], false),
            ("scale", |c| c.scale = 0.5, false),
            ("place", |c| c.place = Some(Place::Middle), true),
            ("offset", |c| c.offset = [3.0, 0.0], true),
        ];
        for (name, change, is_layout) in table {
            let mut changed = NONE;
            change(&mut changed);
            assert_ne!(changed, NONE, "`{name}` changes the value");
            assert_eq!(
                !NONE.layout_eq(&changed),
                is_layout,
                "`{name}`: layout_eq must be {} for a change of it alone",
                !is_layout
            );
            assert!(NONE.layout_eq(&NONE), "`{name}`: a value lays out like itself");
        }
    }
}

/// The props of a node under a `hover` or `pressed` block (M6-05b, ADR 0076).
#[cfg(test)]
mod effective_tests {
    use super::*;
    use kachel_rt::typeinfo::type_info;

    /// A `Length` value of `px` pixels.
    fn length(px: f32) -> Owned {
        Owned::new(vec![f64::from(px).to_bits()], type_info(&Ty::Length))
    }

    /// A block record whose fields are lengths.
    fn block(fields: &[(&str, f32)]) -> Owned {
        let ty = Ty::Record(fields.iter().map(|(label, _)| (label.to_string(), Ty::Length)).collect(), None);
        Owned::new(fields.iter().map(|(_, px)| f64::from(*px).to_bits()).collect(), type_info(&ty))
    }

    fn padding_of(props: &[(Rc<str>, Owned)]) -> Option<f32> {
        crate::opt_length(props, "padding")
    }

    fn state(hovered: bool, pressed: bool) -> State {
        State { hovered, pressed, ..State::default() }
    }

    /// `hover = {padding = 6px}` over `padding = 4px`: idle gives 4, hovered gives 6.
    #[test]
    fn a_hover_block_lays_its_fields_over_the_props_while_hovered() {
        let props: Vec<(Rc<str>, Owned)> =
            vec![("padding".into(), length(4.0)), ("hover".into(), block(&[("padding", 6.0)]))];
        assert_eq!(padding_of(&effective_props(&props, state(false, false))), Some(4.0));
        assert_eq!(padding_of(&effective_props(&props, state(true, false))), Some(6.0));
    }

    /// With both blocks setting `padding` (6 and 8), hovered and pressed gives 8: `pressed` wins over `hover`.
    #[test]
    fn a_pressed_block_wins_over_a_hover_block() {
        let props: Vec<(Rc<str>, Owned)> = vec![
            ("padding".into(), length(4.0)),
            ("hover".into(), block(&[("padding", 6.0)])),
            ("pressed".into(), block(&[("padding", 8.0)])),
        ];
        assert_eq!(padding_of(&effective_props(&props, state(true, true))), Some(8.0));
        assert_eq!(padding_of(&effective_props(&props, state(true, false))), Some(6.0));
    }

    /// A field the node does not have is pushed; a node without an active block borrows its props.
    #[test]
    fn a_field_the_node_lacks_is_added_and_no_block_means_no_copy() {
        let props: Vec<(Rc<str>, Owned)> = vec![("hover".into(), block(&[("gap", 3.0)]))];
        let laid = effective_props(&props, state(true, false));
        assert_eq!(crate::opt_length(&laid, "gap"), Some(3.0));
        assert!(matches!(effective_props(&props, state(false, false)), Cow::Borrowed(_)));
    }

    /// A `Float` value.
    fn float(value: f64) -> Owned {
        Owned::new(vec![value.to_bits()], type_info(&Ty::Float))
    }

    /// A block record whose fields are floats (`opacity`).
    fn float_block(fields: &[(&str, f64)]) -> Owned {
        let ty = Ty::Record(fields.iter().map(|(label, _)| (label.to_string(), Ty::Float)).collect(), None);
        Owned::new(fields.iter().map(|(_, value)| value.to_bits()).collect(), type_info(&ty))
    }

    fn opacity_of(props: &[(Rc<str>, Owned)]) -> Option<f64> {
        let (_, value) = props.iter().find(|(l, _)| &**l == "opacity")?;
        match value.info().ty() {
            Ty::Float => Some(f64::from_bits(value.words()[0])),
            _ => None,
        }
    }

    /// `starting` lays its values over the props while the node is starting, `exiting` while it exits; hover loses to
    /// `starting` (order: hover, pressed, starting, exiting).
    #[test]
    fn lifecycle_blocks_apply_in_their_states() {
        let props: Vec<(Rc<str>, Owned)> = vec![
            ("opacity".into(), float(1.0)),
            ("hover".into(), float_block(&[("opacity", 0.8)])),
            ("starting".into(), float_block(&[("opacity", 0.0)])),
            ("exiting".into(), float_block(&[("opacity", 0.5)])),
        ];
        let idle = State::default();
        assert_eq!(opacity_of(&effective_props(&props, idle)), Some(1.0));
        let starting = State { starting: true, ..State::default() };
        assert_eq!(opacity_of(&effective_props(&props, starting)), Some(0.0));
        let exiting = State { exiting: true, ..State::default() };
        assert_eq!(opacity_of(&effective_props(&props, exiting)), Some(0.5));
        let hovered_starting = State { hovered: true, starting: true, ..State::default() };
        assert_eq!(opacity_of(&effective_props(&props, hovered_starting)), Some(0.0), "starting wins over hover");
    }
}
