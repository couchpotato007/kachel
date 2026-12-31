//! The props of the built-in elements (SPEC 10.1): the one table that sema, lowering and the UI read. The look of an
//! element
//! (padding, spacing, radius, paint, colors, text size, alignment) is written as properties of the element.

use crate::types::Ty;
use crate::ElementRef;

/// The type of a prop (SPEC 10.1). `Handler` is `fn() -> ()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropTy {
    Str,
    Bool,
    Length,
    Handler,
    /// `fn({key, text, ctrl, alt, shift, super}) -> bool`: a key handler, `true` when it handled the key (#115).
    KeyHandler,
    /// `fn(bool) -> ()`: a hover handler, called with `true` when the pointer enters the node and `false` when it
    /// leaves (#117).
    HoverHandler,
    /// `fn({dx, dy, phase, x, y}) -> ()`: a drag handler (ADR 0096); the phase is the prelude enum `Drag`.
    DragHandler,
    /// `fn({dx, dy}) -> ()`: a wheel handler, called with the way of the wheel in px (ADR 0109).
    WheelHandler,
    /// `fn(string) -> ()`: called with the whole new text of a `TextField` after an edit (ADR 0101, #254).
    TextHandler,
    /// `fn(Result[(), string]) -> ()`: called when the pictures of the element's `paint` are ready, or one cannot be shown
    /// (ADR 0091).
    LoadHandler,
    /// A prelude enum by name (`Placement`, `Align`), a value of it (#118).
    Enum(&'static str),
    /// `[Paint]`: the paint stack of an element's box, a list of the prelude enum `Paint` (M6, ADR 0076).
    Paints,
    /// `int`: a count or factor (`grow`, M6).
    Int,
    /// `Color`: a text color (`color`, M6).
    Color,
    /// `float`: a factor (`opacity`, `scale`, M6).
    Float,
    /// `{...}`: a modifier block, a record literal of the element's own properties (`hover`, `pressed`, M6, ADR 0076).
    /// Its type
    /// is the literal's own record type; the checker checks each entry.
    Modifier,
}

/// How a prop is filled in when it is left out (SPEC 10.1). A value is the default of the prop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PropFill {
    /// Sema reports a missing one (E0305).
    Required,
    /// Left out of the element.
    Optional,
    Bool(bool),
    /// The empty list (`paint`).
    EmptyArray,
    /// A variant of a prelude enum without payload, by name (`Below`, `Center`) (#118).
    Variant(&'static str),
    /// A `Length` literal in logical pixels (`0px`) (#118).
    Pixels(f64),
}

/// One prop of a built-in element: its name, its type and how it is filled in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PropSpec {
    pub name: &'static str,
    pub ty: PropTy,
    pub fill: PropFill,
}

/// The props of `Text`, in declaration order. A `Text` is a box around its line: it takes the box properties of `Row`,
/// `Column`
/// and `Box` (`on_click`, the spacing and size props, the flex child props, `radius`, `paint`; M6, SPEC 10.7), but not
/// `gap`,
/// `justify`, `align` or `wrap`, since it has no children. Every built-in element takes `id` last: an optional string
/// that names
/// the node for the inspector (#121); it changes neither layout nor paint.
static TEXT_PROPS: [PropSpec; 54] = [
    PropSpec { name: "text", ty: PropTy::Str, fill: PropFill::Required },
    PropSpec { name: "width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "on_key", ty: PropTy::KeyHandler, fill: PropFill::Optional },
    PropSpec { name: "on_hover", ty: PropTy::HoverHandler, fill: PropFill::Optional },
    PropSpec { name: "on_drag", ty: PropTy::DragHandler, fill: PropFill::Optional },
    PropSpec { name: "on_load", ty: PropTy::LoadHandler, fill: PropFill::Optional },
    PropSpec { name: "on_click", ty: PropTy::Handler, fill: PropFill::Optional },
    PropSpec { name: "on_right_click", ty: PropTy::Handler, fill: PropFill::Optional },
    PropSpec { name: "on_middle_click", ty: PropTy::Handler, fill: PropFill::Optional },
    PropSpec { name: "on_wheel", ty: PropTy::WheelHandler, fill: PropFill::Optional },
    PropSpec { name: "place", ty: PropTy::Enum("Position"), fill: PropFill::Optional },
    PropSpec { name: "x", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "y", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_x", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_y", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_top", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_right", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_bottom", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_left", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin_x", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin_y", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin_top", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin_right", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin_bottom", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin_left", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "min_width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "min_height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "max_width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "max_height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "align_self", ty: PropTy::Enum("Align"), fill: PropFill::Optional },
    PropSpec { name: "grow", ty: PropTy::Int, fill: PropFill::Optional },
    PropSpec { name: "shrink", ty: PropTy::Int, fill: PropFill::Optional },
    PropSpec { name: "radius", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "paint", ty: PropTy::Paints, fill: PropFill::EmptyArray },
    PropSpec { name: "color", ty: PropTy::Color, fill: PropFill::Optional },
    PropSpec { name: "size", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "weight", ty: PropTy::Int, fill: PropFill::Optional },
    PropSpec { name: "font", ty: PropTy::Str, fill: PropFill::Optional },
    PropSpec { name: "opacity", ty: PropTy::Float, fill: PropFill::Optional },
    PropSpec { name: "translate_x", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "translate_y", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "scale", ty: PropTy::Float, fill: PropFill::Optional },
    PropSpec { name: "effect", ty: PropTy::Enum("Effect"), fill: PropFill::Optional },
    PropSpec { name: "hover", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "pressed", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "focused", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "starting", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "exiting", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "focusable", ty: PropTy::Bool, fill: PropFill::Optional },
    PropSpec { name: "in_view", ty: PropTy::Bool, fill: PropFill::Optional },
    PropSpec { name: "id", ty: PropTy::Str, fill: PropFill::Optional },
];

/// The props of `TextField` (ADR 0101, #254), in declaration order: its own props first, then exactly the props of
/// `Text` except `text`, `on_click` and `on_drag` (a press belongs to the cursor, and to the selection in #255). A unit
/// test keeps the rest equal to `TEXT_PROPS`.
static TEXT_FIELD_PROPS: [PropSpec; 57] = [
    PropSpec { name: "text", ty: PropTy::Str, fill: PropFill::Required },
    PropSpec { name: "on_change", ty: PropTy::TextHandler, fill: PropFill::Required },
    PropSpec { name: "on_submit", ty: PropTy::TextHandler, fill: PropFill::Optional },
    PropSpec { name: "placeholder", ty: PropTy::Str, fill: PropFill::Optional },
    PropSpec { name: "autofocus", ty: PropTy::Bool, fill: PropFill::Optional },
    PropSpec { name: "secret", ty: PropTy::Bool, fill: PropFill::Optional },
    PropSpec { name: "placeholder_color", ty: PropTy::Color, fill: PropFill::Optional },
    PropSpec { name: "cursor_color", ty: PropTy::Color, fill: PropFill::Optional },
    PropSpec { name: "selection_color", ty: PropTy::Color, fill: PropFill::Optional },
    PropSpec { name: "width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "on_key", ty: PropTy::KeyHandler, fill: PropFill::Optional },
    PropSpec { name: "on_hover", ty: PropTy::HoverHandler, fill: PropFill::Optional },
    PropSpec { name: "on_load", ty: PropTy::LoadHandler, fill: PropFill::Optional },
    PropSpec { name: "place", ty: PropTy::Enum("Position"), fill: PropFill::Optional },
    PropSpec { name: "x", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "y", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_x", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_y", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_top", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_right", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_bottom", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_left", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin_x", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin_y", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin_top", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin_right", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin_bottom", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin_left", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "min_width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "min_height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "max_width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "max_height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "align_self", ty: PropTy::Enum("Align"), fill: PropFill::Optional },
    PropSpec { name: "grow", ty: PropTy::Int, fill: PropFill::Optional },
    PropSpec { name: "shrink", ty: PropTy::Int, fill: PropFill::Optional },
    PropSpec { name: "radius", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "paint", ty: PropTy::Paints, fill: PropFill::EmptyArray },
    PropSpec { name: "color", ty: PropTy::Color, fill: PropFill::Optional },
    PropSpec { name: "size", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "weight", ty: PropTy::Int, fill: PropFill::Optional },
    PropSpec { name: "font", ty: PropTy::Str, fill: PropFill::Optional },
    PropSpec { name: "opacity", ty: PropTy::Float, fill: PropFill::Optional },
    PropSpec { name: "translate_x", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "translate_y", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "scale", ty: PropTy::Float, fill: PropFill::Optional },
    PropSpec { name: "effect", ty: PropTy::Enum("Effect"), fill: PropFill::Optional },
    PropSpec { name: "hover", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "pressed", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "focused", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "starting", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "exiting", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "focusable", ty: PropTy::Bool, fill: PropFill::Optional },
    PropSpec { name: "in_view", ty: PropTy::Bool, fill: PropFill::Optional },
    PropSpec { name: "id", ty: PropTy::Str, fill: PropFill::Optional },
];

/// The arguments of the variants of `Paint` that glide (M6-07c, ADR 0077): by position, the name of each argument;
/// every
/// listed argument takes a `~`. A `~` on any other argument is E0327.
pub static PAINT_ARGS: &[(&str, &[&str])] = &[
    ("Fill", &["color"]),
    ("Border", &["width", "color"]),
    ("BorderTop", &["width", "color"]),
    ("BorderRight", &["width", "color"]),
    ("BorderBottom", &["width", "color"]),
    ("BorderLeft", &["width", "color"]),
];

/// The properties a modifier block may not hold (E0334, ADR 0076).
pub const NOT_IN_BLOCK: &[&str] = &[
    "on_click",
    "on_right_click",
    "on_middle_click",
    "on_wheel",
    "on_key",
    "on_hover",
    "on_drag",
    "on_load",
    "on_change",
    "on_submit",
    "placeholder",
    "autofocus",
    "secret",
    "on_dismiss",
    "on_close",
    "id",
    "text",
    "title",
    "app_id",
    "place",
    "hover",
    "focused",
    "pressed",
    "starting",
    "exiting",
    "focusable",
    "in_view",
];

/// The props of `Row`, `Column` and `Box`, in declaration order. The named properties of M6 (ADR 0076) are `on_click`,
/// the
/// spacing props (`padding` and its sides and axes, `margin` and its family, `gap`), the size limits, the flex props,
/// `radius`, `paint`, and the placement `place`, `x`, `y`.
static CONTAINER_PROPS: [PropSpec; 57] = [
    PropSpec { name: "on_key", ty: PropTy::KeyHandler, fill: PropFill::Optional },
    PropSpec { name: "on_hover", ty: PropTy::HoverHandler, fill: PropFill::Optional },
    PropSpec { name: "on_drag", ty: PropTy::DragHandler, fill: PropFill::Optional },
    PropSpec { name: "on_load", ty: PropTy::LoadHandler, fill: PropFill::Optional },
    PropSpec { name: "on_click", ty: PropTy::Handler, fill: PropFill::Optional },
    PropSpec { name: "on_right_click", ty: PropTy::Handler, fill: PropFill::Optional },
    PropSpec { name: "on_middle_click", ty: PropTy::Handler, fill: PropFill::Optional },
    PropSpec { name: "on_wheel", ty: PropTy::WheelHandler, fill: PropFill::Optional },
    PropSpec { name: "width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_x", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_y", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_top", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_right", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_bottom", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_left", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin_x", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin_y", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin_top", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin_right", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin_bottom", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin_left", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "gap", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "min_width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "min_height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "max_width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "max_height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "justify", ty: PropTy::Enum("Align"), fill: PropFill::Optional },
    PropSpec { name: "align", ty: PropTy::Enum("Align"), fill: PropFill::Optional },
    PropSpec { name: "align_self", ty: PropTy::Enum("Align"), fill: PropFill::Optional },
    PropSpec { name: "grow", ty: PropTy::Int, fill: PropFill::Optional },
    PropSpec { name: "shrink", ty: PropTy::Int, fill: PropFill::Optional },
    PropSpec { name: "wrap", ty: PropTy::Bool, fill: PropFill::Optional },
    PropSpec { name: "radius", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "paint", ty: PropTy::Paints, fill: PropFill::EmptyArray },
    PropSpec { name: "place", ty: PropTy::Enum("Position"), fill: PropFill::Optional },
    PropSpec { name: "x", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "y", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "color", ty: PropTy::Color, fill: PropFill::Optional },
    PropSpec { name: "size", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "weight", ty: PropTy::Int, fill: PropFill::Optional },
    PropSpec { name: "font", ty: PropTy::Str, fill: PropFill::Optional },
    PropSpec { name: "opacity", ty: PropTy::Float, fill: PropFill::Optional },
    PropSpec { name: "translate_x", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "translate_y", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "scale", ty: PropTy::Float, fill: PropFill::Optional },
    PropSpec { name: "effect", ty: PropTy::Enum("Effect"), fill: PropFill::Optional },
    PropSpec { name: "hover", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "pressed", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "focused", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "starting", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "exiting", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "focusable", ty: PropTy::Bool, fill: PropFill::Optional },
    PropSpec { name: "in_view", ty: PropTy::Bool, fill: PropFill::Optional },
    PropSpec { name: "id", ty: PropTy::Str, fill: PropFill::Optional },
];

/// The props of `Scroll` (ADR 0100, #253), in declaration order: `horizontal`, `bar_width` and `bar_color`, then
/// exactly the props of a container (`Row`, `Column`, `Box`). A unit test keeps the two tables equal, so they cannot
/// drift apart.
static SCROLL_PROPS: [PropSpec; 59] = [
    PropSpec { name: "horizontal", ty: PropTy::Bool, fill: PropFill::Optional },
    PropSpec { name: "bar_width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "bar_color", ty: PropTy::Color, fill: PropFill::Optional },
    PropSpec { name: "on_key", ty: PropTy::KeyHandler, fill: PropFill::Optional },
    PropSpec { name: "on_hover", ty: PropTy::HoverHandler, fill: PropFill::Optional },
    PropSpec { name: "on_drag", ty: PropTy::DragHandler, fill: PropFill::Optional },
    PropSpec { name: "on_load", ty: PropTy::LoadHandler, fill: PropFill::Optional },
    PropSpec { name: "on_click", ty: PropTy::Handler, fill: PropFill::Optional },
    PropSpec { name: "on_right_click", ty: PropTy::Handler, fill: PropFill::Optional },
    PropSpec { name: "on_middle_click", ty: PropTy::Handler, fill: PropFill::Optional },
    PropSpec { name: "width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_x", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_y", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_top", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_right", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_bottom", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_left", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin_x", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin_y", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin_top", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin_right", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin_bottom", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "margin_left", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "gap", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "min_width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "min_height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "max_width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "max_height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "justify", ty: PropTy::Enum("Align"), fill: PropFill::Optional },
    PropSpec { name: "align", ty: PropTy::Enum("Align"), fill: PropFill::Optional },
    PropSpec { name: "align_self", ty: PropTy::Enum("Align"), fill: PropFill::Optional },
    PropSpec { name: "grow", ty: PropTy::Int, fill: PropFill::Optional },
    PropSpec { name: "shrink", ty: PropTy::Int, fill: PropFill::Optional },
    PropSpec { name: "wrap", ty: PropTy::Bool, fill: PropFill::Optional },
    PropSpec { name: "radius", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "paint", ty: PropTy::Paints, fill: PropFill::EmptyArray },
    PropSpec { name: "place", ty: PropTy::Enum("Position"), fill: PropFill::Optional },
    PropSpec { name: "x", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "y", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "color", ty: PropTy::Color, fill: PropFill::Optional },
    PropSpec { name: "size", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "weight", ty: PropTy::Int, fill: PropFill::Optional },
    PropSpec { name: "font", ty: PropTy::Str, fill: PropFill::Optional },
    PropSpec { name: "opacity", ty: PropTy::Float, fill: PropFill::Optional },
    PropSpec { name: "translate_x", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "translate_y", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "scale", ty: PropTy::Float, fill: PropFill::Optional },
    PropSpec { name: "effect", ty: PropTy::Enum("Effect"), fill: PropFill::Optional },
    PropSpec { name: "hover", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "pressed", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "focused", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "starting", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "exiting", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "focusable", ty: PropTy::Bool, fill: PropFill::Optional },
    PropSpec { name: "in_view", ty: PropTy::Bool, fill: PropFill::Optional },
    PropSpec { name: "id", ty: PropTy::Str, fill: PropFill::Optional },
];

/// The props of `Popup`, in declaration order (#118). The named properties of M6 (ADR 0076) it takes are the spacing
/// props
/// (`padding` and its sides and axes, `gap`), the size limits (`min_width` and the rest), `radius` and `paint`; a popup
/// has no
/// margin or flex props (its `align` is the placement align), and is no flex child. Its children are its content.
static POPUP_PROPS: [PropSpec; 42] = [
    PropSpec { name: "placement", ty: PropTy::Enum("Placement"), fill: PropFill::Variant("Below") },
    PropSpec { name: "align", ty: PropTy::Enum("Align"), fill: PropFill::Variant("Center") },
    PropSpec { name: "offset", ty: PropTy::Length, fill: PropFill::Pixels(0.0) },
    PropSpec { name: "on_dismiss", ty: PropTy::Handler, fill: PropFill::Optional },
    PropSpec { name: "on_hover", ty: PropTy::HoverHandler, fill: PropFill::Optional },
    PropSpec { name: "on_drag", ty: PropTy::DragHandler, fill: PropFill::Optional },
    PropSpec { name: "on_wheel", ty: PropTy::WheelHandler, fill: PropFill::Optional },
    PropSpec { name: "on_load", ty: PropTy::LoadHandler, fill: PropFill::Optional },
    PropSpec { name: "on_key", ty: PropTy::KeyHandler, fill: PropFill::Optional },
    PropSpec { name: "padding", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_x", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_y", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_top", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_right", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_bottom", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_left", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "gap", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "min_width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "min_height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "max_width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "max_height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "radius", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "paint", ty: PropTy::Paints, fill: PropFill::EmptyArray },
    PropSpec { name: "effect", ty: PropTy::Enum("Effect"), fill: PropFill::Optional },
    PropSpec { name: "width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "color", ty: PropTy::Color, fill: PropFill::Optional },
    PropSpec { name: "size", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "weight", ty: PropTy::Int, fill: PropFill::Optional },
    PropSpec { name: "font", ty: PropTy::Str, fill: PropFill::Optional },
    PropSpec { name: "opacity", ty: PropTy::Float, fill: PropFill::Optional },
    PropSpec { name: "translate_x", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "translate_y", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "scale", ty: PropTy::Float, fill: PropFill::Optional },
    PropSpec { name: "hover", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "pressed", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "focused", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "starting", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "exiting", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "focusable", ty: PropTy::Bool, fill: PropFill::Optional },
    PropSpec { name: "in_view", ty: PropTy::Bool, fill: PropFill::Optional },
    PropSpec { name: "id", ty: PropTy::Str, fill: PropFill::Optional },
];

/// The props of `Panel`, in declaration order (#120, `on_dismiss` in #125). The named properties of M6 (ADR 0076) it
/// takes are
/// the spacing props (`padding` and its sides and axes, `gap`), the size limits, `radius` and `paint`; its `margin` is
/// the
/// distance to the output edge, not the spacing family. Its children are its content. A panel is open while it is
/// rendered,
/// on the output of the surface that holds it.
static PANEL_PROPS: [PropSpec; 44] = [
    PropSpec { name: "position", ty: PropTy::Enum("Position"), fill: PropFill::Variant("TopCenter") },
    PropSpec { name: "margin", ty: PropTy::Length, fill: PropFill::Pixels(0.0) },
    PropSpec { name: "keyboard", ty: PropTy::Enum("Keyboard"), fill: PropFill::Variant("OnDemand") },
    PropSpec { name: "exclusive_zone", ty: PropTy::Length, fill: PropFill::Pixels(0.0) },
    PropSpec { name: "click_through", ty: PropTy::Bool, fill: PropFill::Optional },
    PropSpec { name: "on_dismiss", ty: PropTy::Handler, fill: PropFill::Optional },
    PropSpec { name: "on_hover", ty: PropTy::HoverHandler, fill: PropFill::Optional },
    PropSpec { name: "on_drag", ty: PropTy::DragHandler, fill: PropFill::Optional },
    PropSpec { name: "on_wheel", ty: PropTy::WheelHandler, fill: PropFill::Optional },
    PropSpec { name: "on_load", ty: PropTy::LoadHandler, fill: PropFill::Optional },
    PropSpec { name: "on_key", ty: PropTy::KeyHandler, fill: PropFill::Optional },
    PropSpec { name: "padding", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_x", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_y", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_top", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_right", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_bottom", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_left", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "gap", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "min_width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "min_height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "max_width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "max_height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "radius", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "paint", ty: PropTy::Paints, fill: PropFill::EmptyArray },
    PropSpec { name: "effect", ty: PropTy::Enum("Effect"), fill: PropFill::Optional },
    PropSpec { name: "width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "color", ty: PropTy::Color, fill: PropFill::Optional },
    PropSpec { name: "size", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "weight", ty: PropTy::Int, fill: PropFill::Optional },
    PropSpec { name: "font", ty: PropTy::Str, fill: PropFill::Optional },
    PropSpec { name: "opacity", ty: PropTy::Float, fill: PropFill::Optional },
    PropSpec { name: "translate_x", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "translate_y", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "scale", ty: PropTy::Float, fill: PropFill::Optional },
    PropSpec { name: "hover", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "pressed", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "focused", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "starting", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "exiting", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "focusable", ty: PropTy::Bool, fill: PropFill::Optional },
    PropSpec { name: "in_view", ty: PropTy::Bool, fill: PropFill::Optional },
    PropSpec { name: "id", ty: PropTy::Str, fill: PropFill::Optional },
];

/// The props of `Window`, in declaration order (ADR 0099): its title and app id, the required `on_close`, and the props of a
/// `Panel` that do not place it. `width` and `height` are its first size, `min_width` and `min_height` its smallest one: the
/// compositor decides the size after that. A window is open while it is rendered.
static WINDOW_PROPS: [PropSpec; 39] = [
    PropSpec { name: "title", ty: PropTy::Str, fill: PropFill::Optional },
    PropSpec { name: "app_id", ty: PropTy::Str, fill: PropFill::Optional },
    PropSpec { name: "on_close", ty: PropTy::Handler, fill: PropFill::Required },
    PropSpec { name: "on_hover", ty: PropTy::HoverHandler, fill: PropFill::Optional },
    PropSpec { name: "on_drag", ty: PropTy::DragHandler, fill: PropFill::Optional },
    PropSpec { name: "on_wheel", ty: PropTy::WheelHandler, fill: PropFill::Optional },
    PropSpec { name: "on_load", ty: PropTy::LoadHandler, fill: PropFill::Optional },
    PropSpec { name: "on_key", ty: PropTy::KeyHandler, fill: PropFill::Optional },
    PropSpec { name: "padding", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_x", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_y", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_top", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_right", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_bottom", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "padding_left", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "gap", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "min_width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "min_height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "radius", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "paint", ty: PropTy::Paints, fill: PropFill::EmptyArray },
    PropSpec { name: "effect", ty: PropTy::Enum("Effect"), fill: PropFill::Optional },
    PropSpec { name: "width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "color", ty: PropTy::Color, fill: PropFill::Optional },
    PropSpec { name: "size", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "weight", ty: PropTy::Int, fill: PropFill::Optional },
    PropSpec { name: "font", ty: PropTy::Str, fill: PropFill::Optional },
    PropSpec { name: "opacity", ty: PropTy::Float, fill: PropFill::Optional },
    PropSpec { name: "translate_x", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "translate_y", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "scale", ty: PropTy::Float, fill: PropFill::Optional },
    PropSpec { name: "hover", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "pressed", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "focused", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "starting", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "exiting", ty: PropTy::Modifier, fill: PropFill::Optional },
    PropSpec { name: "focusable", ty: PropTy::Bool, fill: PropFill::Optional },
    PropSpec { name: "in_view", ty: PropTy::Bool, fill: PropFill::Optional },
    PropSpec { name: "id", ty: PropTy::Str, fill: PropFill::Optional },
];

/// The props of a built-in element (SPEC 10.1) in declaration order, `width` and `height` (optional) included. A
/// component has no built-in props here, so it gets none.
pub fn element_props(element: ElementRef) -> &'static [PropSpec] {
    match element {
        ElementRef::Text => &TEXT_PROPS,
        ElementRef::Row | ElementRef::Column | ElementRef::Box => &CONTAINER_PROPS,
        ElementRef::Scroll => &SCROLL_PROPS,
        ElementRef::TextField => &TEXT_FIELD_PROPS,
        ElementRef::Popup => &POPUP_PROPS,
        ElementRef::Panel => &PANEL_PROPS,
        ElementRef::Window => &WINDOW_PROPS,
        ElementRef::Component(_) => &[],
    }
}

/// The default of a field of an options record (M6, ADR 0076).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OptionDefault {
    Length(f64),
    Color([u8; 4]),
    /// A variant of a prelude enum, by the enum's name and the variant's name (`Fit`'s `Stretch`, #175).
    Variant {
        enum_name: &'static str,
        variant: &'static str,
    },
}

/// The options records of the prelude: a record literal written directly as the argument of one of these variants may
/// leave fields out, which get these defaults (M6, ADR 0076). Unknown fields are E0332.
pub static OPTIONS: &[(&str, &str, &[(&str, OptionDefault)])] = &[
    (
        "Paint",
        "Shadow",
        &[
            ("x", OptionDefault::Length(0.0)),
            ("y", OptionDefault::Length(0.0)),
            ("blur", OptionDefault::Length(0.0)),
            ("spread", OptionDefault::Length(0.0)),
            ("color", OptionDefault::Color([0, 0, 0, 0x40])),
        ],
    ),
    (
        "Paint",
        "Image",
        &[
            ("slice", OptionDefault::Length(0.0)),
            ("fit", OptionDefault::Variant { enum_name: "Fit", variant: "Stretch" }),
        ],
    ),
    (
        "Paint",
        "Pixels",
        &[
            ("slice", OptionDefault::Length(0.0)),
            ("fit", OptionDefault::Variant { enum_name: "Fit", variant: "Stretch" }),
        ],
    ),
];

/// The options of the variant `variant` of the prelude enum `enum_name`, in table order, if it takes options (M6, ADR
/// 0076).
pub fn options_of(enum_name: &str, variant: &str) -> Option<&'static [(&'static str, OptionDefault)]> {
    OPTIONS.iter().find(|(e, v, _)| *e == enum_name && *v == variant).map(|(_, _, fields)| *fields)
}

/// The record a key handler takes (#115): the xkb key name, the text it produces and the modifier flags. The labels are
/// sorted, as every record type is.
pub fn key_record_ty() -> Ty {
    let fields = ["alt", "ctrl", "name", "shift", "super", "text"]
        .iter()
        .map(|label| {
            let ty = if *label == "name" || *label == "text" { Ty::Str } else { Ty::Bool };
            (label.to_string(), ty)
        })
        .collect();
    Ty::Record(fields, None)
}

/// The record that `on_drag` gets, with `phase` as the type of its phase, the prelude enum `Drag` (ADR 0096).
pub fn drag_record_ty(phase: Ty) -> Ty {
    let mut fields: Vec<(String, Ty)> = ["dx", "dy", "x", "y"].map(|label| (label.to_string(), Ty::Length)).into();
    fields.insert(2, ("phase".to_string(), phase));
    Ty::Record(fields, None)
}

/// The record that `on_wheel` gets: the way of the wheel in px, `dx` and `dy` (ADR 0109).
pub fn wheel_record_ty() -> Ty {
    Ty::Record(["dx", "dy"].map(|label| (label.to_string(), Ty::Length)).into(), None)
}

/// The candidate closest to `name` (see `kachel_diag::similar_names`), if there is one: a typo's hint (E0306).
pub fn closest_name<'a>(name: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    kachel_diag::similar_names(name, candidates, 1).first().copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Scroll` takes the props of a container, `horizontal` first and the bar props after it (ADR 0100, #253): the
    /// container's props must not drift apart from the rest.
    /// `TextField` takes its own props first (ADR 0101, #254, #255), then the props of `Text` except `text`, `on_click`
    /// and `on_drag`: a press belongs to the cursor, and to the selection in #255. The rest must not drift from `Text`.
    /// The buttons and the wheel (ADR 0109) are left out too: a field takes the press and the wheel as it takes the click.
    #[test]
    fn text_field_takes_the_props_of_text_but_no_press() {
        let field = element_props(ElementRef::TextField);
        let own: Vec<(&str, PropTy, PropFill)> = field[..9].iter().map(|s| (s.name, s.ty, s.fill)).collect();
        assert_eq!(
            own,
            vec![
                ("text", PropTy::Str, PropFill::Required),
                ("on_change", PropTy::TextHandler, PropFill::Required),
                ("on_submit", PropTy::TextHandler, PropFill::Optional),
                ("placeholder", PropTy::Str, PropFill::Optional),
                ("autofocus", PropTy::Bool, PropFill::Optional),
                ("secret", PropTy::Bool, PropFill::Optional),
                ("placeholder_color", PropTy::Color, PropFill::Optional),
                ("cursor_color", PropTy::Color, PropFill::Optional),
                ("selection_color", PropTy::Color, PropFill::Optional),
            ]
        );
        let rest: Vec<PropSpec> = element_props(ElementRef::Text)
            .iter()
            .filter(|s| {
                !matches!(s.name, "text" | "on_click" | "on_drag" | "on_right_click" | "on_middle_click" | "on_wheel")
            })
            .copied()
            .collect();
        assert_eq!(&field[9..], &rest[..]);
        assert!(field
            .iter()
            .all(|s| !matches!(s.name, "on_click" | "on_drag" | "on_right_click" | "on_middle_click" | "on_wheel")));
    }

    /// A secret field is a property of the field itself: it may change while the field is there, so a modifier block
    /// may not hold it (E0334), like `autofocus` (ADR 0119).
    #[test]
    fn secret_is_a_field_prop_that_a_modifier_block_may_not_hold() {
        let field = element_props(ElementRef::TextField);
        let secret = field.iter().find(|s| s.name == "secret").expect("TextField has `secret`");
        assert_eq!((secret.ty, secret.fill), (PropTy::Bool, PropFill::Optional));
        assert!(NOT_IN_BLOCK.contains(&"secret"));
    }

    #[test]
    fn scroll_takes_the_props_of_a_container_and_horizontal() {
        let scroll = element_props(ElementRef::Scroll);
        assert_eq!(scroll[0].name, "horizontal");
        assert_eq!(scroll[0].ty, PropTy::Bool);
        assert_eq!(scroll[1].name, "bar_width");
        assert_eq!(scroll[1].ty, PropTy::Length);
        assert_eq!(scroll[2].name, "bar_color");
        assert_eq!(scroll[2].ty, PropTy::Color);
        // The wheel scrolls it, so it has no `on_wheel` (ADR 0109).
        let column: Vec<PropSpec> =
            element_props(ElementRef::Column).iter().filter(|s| s.name != "on_wheel").copied().collect();
        assert_eq!(&scroll[3..], &column[..]);
    }

    #[test]
    fn a_typo_finds_the_closest_prop_within_two_edits() {
        let props = ["on_key", "padding", "radius", "paint", "id"];
        assert_eq!(closest_name("padin", props), Some("padding"));
        assert_eq!(closest_name("paddnig", props), Some("padding"));
        assert_eq!(closest_name("raidus", props), Some("radius"));
        assert_eq!(closest_name("pain", props), Some("paint"));
    }

    #[test]
    fn a_name_far_from_every_prop_has_no_hint() {
        let props = ["on_key", "padding", "radius", "paint", "id"];
        assert_eq!(closest_name("bogus", props), None);
        assert_eq!(closest_name("margin", props), None);
        assert_eq!(closest_name("x", props), None, "one letter is not a hint for any prop");
    }

    #[test]
    fn the_closest_of_several_candidates_wins() {
        assert_eq!(closest_name("widht", ["width", "height", "with"]), Some("width"));
    }
}
