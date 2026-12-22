//! The `style` property of the built-in elements (ADR 0033, M4 ticket #91). The list of utilities of an element is folded,
//! in order (later wins), into the computed values that layout and paint use. The start values are the defaults of the
//! CSS-like model: nothing is padded, margined, colored or sized, and the inherited values come from the parent. The scene
//! JSON shows the utilities as written, each with `overridden` when a later one wins, and the computed values.

use std::borrow::Cow;
use std::rc::Rc;

use kachel_ir::{Owned, Ty};

use crate::{Align, Kind, Node};

/// What the payload of a utility is: a spacing `Size` (a step or a free length), a sizing `Size`, a `Color`, a `Length`
/// (a border width, a radius, a text size, in pixels) or an `int` (a font weight, an opacity in percent).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Payload {
    /// A spacing `Size` or a sizing `Size` (a step or a free length).
    Size,
    /// A `Color`.
    Color,
    /// A `Length` in logical pixels, not on the 4px scale (`s.border_px(3px)`).
    Length,
    /// A `Duration` in milliseconds (`s.duration(200ms)`), a negative one read as 0.
    Duration,
    /// An `int` (`s.font_weight(500)`, `s.opacity(50)`).
    Int,
    /// No payload: the utility is a constant of the package (`s.grow`, `s.justify_between`).
    None,
    /// A list of utilities: a modifier (`s.hover([...])`, `s.pressed([...])`), see `Item`.
    Styles,
}

/// One utility of `kachel/style`: its variant of `Style`, the name of its function (the written name), its payload, and
/// its named constants with their values. The table `UTILITIES` is in the order of the variants of `Style`: the UI reads a
/// value by its tag (ADR 0033).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spec {
    pub variant: &'static str,
    pub written: &'static str,
    pub payload: Payload,
    /// The named constants of this variant with their value, in the order of the package. The first one with the value
    /// of a utility is its written name (`rounded_sm` for 4px, not `rounded`).
    pub named: &'static [(&'static str, f64)],
}

/// The utilities of `kachel/style` in the order of the variants of `Style`. A unit test checks the table against the
/// source of the package.
pub const UTILITIES: &[Spec] = &[
    Spec { variant: "P", written: "p", payload: Payload::Size, named: &[] },
    Spec { variant: "Px", written: "px", payload: Payload::Size, named: &[] },
    Spec { variant: "Py", written: "py", payload: Payload::Size, named: &[] },
    Spec { variant: "Pt", written: "pt", payload: Payload::Size, named: &[] },
    Spec { variant: "Pr", written: "pr", payload: Payload::Size, named: &[] },
    Spec { variant: "Pb", written: "pb", payload: Payload::Size, named: &[] },
    Spec { variant: "Pl", written: "pl", payload: Payload::Size, named: &[] },
    Spec { variant: "M", written: "m", payload: Payload::Size, named: &[] },
    Spec { variant: "Mx", written: "mx", payload: Payload::Size, named: &[] },
    Spec { variant: "My", written: "my", payload: Payload::Size, named: &[] },
    Spec { variant: "Mt", written: "mt", payload: Payload::Size, named: &[] },
    Spec { variant: "Mr", written: "mr", payload: Payload::Size, named: &[] },
    Spec { variant: "Mb", written: "mb", payload: Payload::Size, named: &[] },
    Spec { variant: "Ml", written: "ml", payload: Payload::Size, named: &[] },
    Spec { variant: "Gap", written: "gap", payload: Payload::Size, named: &[] },
    Spec { variant: "Bg", written: "bg", payload: Payload::Color, named: &[] },
    Spec { variant: "Fg", written: "fg", payload: Payload::Color, named: &[] },
    Spec { variant: "JustifyStart", written: "justify_start", payload: Payload::None, named: &[] },
    Spec { variant: "JustifyCenter", written: "justify_center", payload: Payload::None, named: &[] },
    Spec { variant: "JustifyEnd", written: "justify_end", payload: Payload::None, named: &[] },
    Spec { variant: "JustifyBetween", written: "justify_between", payload: Payload::None, named: &[] },
    Spec { variant: "ItemsStart", written: "items_start", payload: Payload::None, named: &[] },
    Spec { variant: "ItemsCenter", written: "items_center", payload: Payload::None, named: &[] },
    Spec { variant: "ItemsEnd", written: "items_end", payload: Payload::None, named: &[] },
    Spec { variant: "Grow", written: "grow", payload: Payload::None, named: &[] },
    Spec { variant: "Grow0", written: "grow_0", payload: Payload::None, named: &[] },
    Spec { variant: "Shrink", written: "shrink", payload: Payload::None, named: &[] },
    Spec { variant: "Shrink0", written: "shrink_0", payload: Payload::None, named: &[] },
    Spec { variant: "W", written: "w", payload: Payload::Size, named: &[] },
    Spec { variant: "H", written: "h", payload: Payload::Size, named: &[] },
    Spec { variant: "MinW", written: "min_w", payload: Payload::Size, named: &[] },
    Spec { variant: "MinH", written: "min_h", payload: Payload::Size, named: &[] },
    Spec { variant: "MaxW", written: "max_w", payload: Payload::Size, named: &[] },
    Spec { variant: "MaxH", written: "max_h", payload: Payload::Size, named: &[] },
    Spec {
        variant: "Border",
        written: "border",
        payload: Payload::Length,
        named: &[("border", 1.0), ("border_0", 0.0), ("border_2", 2.0), ("border_4", 4.0), ("border_8", 8.0)],
    },
    Spec { variant: "BorderX", written: "border_x", payload: Payload::Length, named: &[("border_x", 1.0)] },
    Spec { variant: "BorderY", written: "border_y", payload: Payload::Length, named: &[("border_y", 1.0)] },
    Spec { variant: "BorderT", written: "border_t", payload: Payload::Length, named: &[("border_t", 1.0)] },
    Spec { variant: "BorderR", written: "border_r", payload: Payload::Length, named: &[("border_r", 1.0)] },
    Spec { variant: "BorderB", written: "border_b", payload: Payload::Length, named: &[("border_b", 1.0)] },
    Spec { variant: "BorderL", written: "border_l", payload: Payload::Length, named: &[("border_l", 1.0)] },
    Spec { variant: "BorderColor", written: "border_color", payload: Payload::Color, named: &[] },
    Spec {
        variant: "Rounded",
        written: "rounded",
        payload: Payload::Length,
        named: &[
            ("rounded_none", 0.0),
            ("rounded_xs", 2.0),
            ("rounded_sm", 4.0),
            ("rounded", 4.0),
            ("rounded_md", 6.0),
            ("rounded_lg", 8.0),
            ("rounded_xl", 12.0),
            ("rounded_2xl", 16.0),
            ("rounded_3xl", 24.0),
            ("rounded_4xl", 32.0),
            ("rounded_full", 9999.0),
        ],
    },
    Spec {
        variant: "TextSize",
        written: "text",
        payload: Payload::Length,
        named: &[
            ("text_xs", 12.0),
            ("text_sm", 14.0),
            ("text_base", 16.0),
            ("text_lg", 18.0),
            ("text_xl", 20.0),
            ("text_2xl", 24.0),
            ("text_3xl", 30.0),
        ],
    },
    Spec {
        variant: "FontWeight",
        written: "font_weight",
        payload: Payload::Int,
        named: &[("font_normal", 400.0), ("font_medium", 500.0), ("font_semibold", 600.0), ("font_bold", 700.0)],
    },
    Spec { variant: "Opacity", written: "opacity", payload: Payload::Int, named: &[] },
    Spec {
        variant: "Transition",
        written: "transition",
        payload: Payload::Int,
        named: &[
            ("transition_colors", 1.0),
            ("transition_opacity", 2.0),
            ("transition_shadow", 4.0),
            ("transition", 7.0),
            ("transition_transform", 8.0),
            ("transition_all", 31.0),
            ("transition_none", 0.0),
        ],
    },
    Spec {
        variant: "TransitionDuration",
        written: "duration",
        payload: Payload::Duration,
        named: &[
            ("duration_75", 75.0),
            ("duration_100", 100.0),
            ("duration_150", 150.0),
            ("duration_200", 200.0),
            ("duration_300", 300.0),
            ("duration_500", 500.0),
            ("duration_700", 700.0),
            ("duration_1000", 1000.0),
        ],
    },
    Spec {
        variant: "Ease",
        written: "ease",
        payload: Payload::Int,
        named: &[("ease_linear", 0.0), ("ease_in", 1.0), ("ease_out", 2.0), ("ease_in_out", 3.0)],
    },
    Spec { variant: "TranslateX", written: "translate_x", payload: Payload::Size, named: &[] },
    Spec { variant: "TranslateY", written: "translate_y", payload: Payload::Size, named: &[] },
    Spec {
        variant: "Scale",
        written: "scale",
        payload: Payload::Int,
        named: &[
            ("scale_0", 0.0),
            ("scale_50", 50.0),
            ("scale_75", 75.0),
            ("scale_90", 90.0),
            ("scale_95", 95.0),
            ("scale_100", 100.0),
            ("scale_105", 105.0),
            ("scale_110", 110.0),
            ("scale_125", 125.0),
            ("scale_150", 150.0),
        ],
    },
    Spec {
        variant: "TransitionDelay",
        written: "delay",
        payload: Payload::Duration,
        named: &[
            ("delay_0", 0.0),
            ("delay_75", 75.0),
            ("delay_100", 100.0),
            ("delay_150", 150.0),
            ("delay_200", 200.0),
            ("delay_300", 300.0),
            ("delay_500", 500.0),
            ("delay_700", 700.0),
            ("delay_1000", 1000.0),
        ],
    },
    Spec {
        variant: "Shadow",
        written: "shadow",
        payload: Payload::Int,
        named: &[
            ("shadow_none", 0.0),
            ("shadow_2xs", 1.0),
            ("shadow_xs", 2.0),
            ("shadow_sm", 3.0),
            ("shadow", 3.0),
            ("shadow_md", 4.0),
            ("shadow_lg", 5.0),
            ("shadow_xl", 6.0),
            ("shadow_2xl", 7.0),
        ],
    },
    Spec { variant: "ShadowColor", written: "shadow_color", payload: Payload::Color, named: &[] },
    Spec {
        variant: "BgLinear",
        written: "bg_linear",
        payload: Payload::Int,
        named: &[
            ("bg_linear_to_t", 0.0),
            ("bg_linear_to_tr", 1.0),
            ("bg_linear_to_r", 2.0),
            ("bg_linear_to_br", 3.0),
            ("bg_linear_to_b", 4.0),
            ("bg_linear_to_bl", 5.0),
            ("bg_linear_to_l", 6.0),
            ("bg_linear_to_tl", 7.0),
        ],
    },
    Spec { variant: "GradientFrom", written: "from", payload: Payload::Color, named: &[] },
    Spec { variant: "GradientVia", written: "via", payload: Payload::Color, named: &[] },
    Spec { variant: "GradientTo", written: "to", payload: Payload::Color, named: &[] },
    Spec { variant: "SelfAuto", written: "self_auto", payload: Payload::None, named: &[] },
    Spec { variant: "SelfStart", written: "self_start", payload: Payload::None, named: &[] },
    Spec { variant: "SelfCenter", written: "self_center", payload: Payload::None, named: &[] },
    Spec { variant: "SelfEnd", written: "self_end", payload: Payload::None, named: &[] },
    Spec { variant: "SelfStretch", written: "self_stretch", payload: Payload::None, named: &[] },
    Spec { variant: "FlexWrap", written: "flex_wrap", payload: Payload::None, named: &[] },
    Spec { variant: "FlexNowrap", written: "flex_nowrap", payload: Payload::None, named: &[] },
    Spec { variant: "Hover", written: "hover", payload: Payload::Styles, named: &[] },
    Spec { variant: "Pressed", written: "pressed", payload: Payload::Styles, named: &[] },
    Spec { variant: "Starting", written: "starting", payload: Payload::Styles, named: &[] },
    Spec { variant: "Exiting", written: "exiting", payload: Payload::Styles, named: &[] },
];

/// The value of a utility: a step of the 4px scale, a free length in logical pixels, a color, an int (a font weight, a
/// percent), or nothing (a constant utility such as `grow`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    Steps(i64),
    Pixels(f32),
    Color([u8; 4]),
    Int(i64),
    Unit,
}

/// A utility of an element's list, read from its value.
#[derive(Debug, Clone, PartialEq)]
pub struct Applied {
    pub spec: Spec,
    pub value: Value,
}

/// An entry of an element's list: a utility, or a modifier that wraps a list (ADR 0033, point 5).
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Utility(Applied),
    Modifier(Modifier),
}

/// A modifier: its list applies while its state holds for the node (`hover` while hovered, `pressed` while pressed).
#[derive(Debug, Clone, PartialEq)]
pub struct Modifier {
    pub kind: ModifierKind,
    pub styles: Vec<Item>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModifierKind {
    Hover,
    Pressed,
    /// The values an element glides from when it appears (#112): applied only in the fold of a first frame (`State::starting`).
    Starting,
    /// The values an element glides to while it leaves (#112): applied only in the fold of a ghost (`State::exiting`).
    Exiting,
}

impl ModifierKind {
    /// The variant of `Style` and the written name of the modifier.
    fn variant(self) -> &'static str {
        match self {
            ModifierKind::Hover => "Hover",
            ModifierKind::Pressed => "Pressed",
            ModifierKind::Starting => "Starting",
            ModifierKind::Exiting => "Exiting",
        }
    }

    fn written(self) -> &'static str {
        match self {
            ModifierKind::Hover => "hover",
            ModifierKind::Pressed => "pressed",
            ModifierKind::Starting => "starting",
            ModifierKind::Exiting => "exiting",
        }
    }

    /// Whether the state of the node makes the modifier apply.
    fn holds(self, state: State) -> bool {
        match self {
            ModifierKind::Hover => state.hovered,
            ModifierKind::Pressed => state.pressed,
            ModifierKind::Starting => state.starting,
            ModifierKind::Exiting => state.exiting,
        }
    }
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
    /// The easing of the `ease` utility's number (`ease_linear` is 0, `ease_in_out` is 3); other numbers are `Default`.
    pub(crate) fn from_int(n: i64) -> Easing {
        match n {
            0 => Easing::Linear,
            1 => Easing::In,
            2 => Easing::Out,
            3 => Easing::InOut,
            _ => Easing::Default,
        }
    }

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

/// The layers of the shadow `n` (`Shadow(n)`), or none for `shadow_none`. The values are Tailwind v4's (ADR 0070): the
/// colour is black with the alpha of the layer.
fn shadow_layers(n: i64) -> Option<ShadowSpec> {
    const A05: u8 = 13;
    const A10: u8 = 26;
    const A25: u8 = 64;
    let raw: &[(f32, f32, f32, f32, u8)] = match n {
        1 => &[(0.0, 1.0, 0.0, 0.0, A05)],
        2 => &[(0.0, 1.0, 2.0, 0.0, A05)],
        3 => &[(0.0, 1.0, 3.0, 0.0, A10), (0.0, 1.0, 2.0, -1.0, A10)],
        4 => &[(0.0, 4.0, 6.0, -1.0, A10), (0.0, 2.0, 4.0, -2.0, A10)],
        5 => &[(0.0, 10.0, 15.0, -3.0, A10), (0.0, 4.0, 6.0, -4.0, A10)],
        6 => &[(0.0, 20.0, 25.0, -5.0, A10), (0.0, 8.0, 10.0, -6.0, A10)],
        7 => &[(0.0, 25.0, 50.0, -12.0, A25)],
        _ => return None,
    };
    let zero = ShadowLayer { x: 0.0, y: 0.0, blur: 0.0, spread: 0.0, color: [0; 4] };
    let mut layers = [zero; 2];
    for (layer, &(x, y, blur, spread, alpha)) in layers.iter_mut().zip(raw) {
        *layer = ShadowLayer { x, y, blur, spread, color: [0, 0, 0, alpha] };
    }
    Some(ShadowSpec { layers, count: raw.len() })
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

/// One entry of the list as the scene shows it: the utility as written, and whether a later entry overrides all it writes.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub variant: &'static str,
    pub written: String,
    pub overridden: bool,
    /// For a modifier: whether it applies, that is its state holds and every modifier around it applies too. `None` for a
    /// utility.
    pub active: Option<bool>,
    /// For a modifier: its entries, as written. Empty for a utility.
    pub styles: Vec<Entry>,
}

/// An inherited value and whether it came from a utility (its own or one it inherited). A value that does not come from a
/// utility is the root default, which is not listed as inherited.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Passed<T> {
    pub value: T,
    /// Whether it was set by a utility or a named property (its own or one it inherited).
    pub utility: bool,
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
    /// The root defaults, which no utility sets.
    fn default() -> Self {
        Inherit {
            color: Passed { value: DEFAULT_COLOR, utility: false },
            text_size: Passed { value: DEFAULT_TEXT_SIZE, utility: false },
            font_weight: Passed { value: DEFAULT_FONT_WEIGHT, utility: false },
        }
    }
}

/// The folded style of one element: its entries, its computed values, the names of the values it inherited from its
/// parent (`inherited`, in the order color, text size, font weight), and the values its children may inherit.
#[derive(Debug, Clone, PartialEq)]
pub struct Folded {
    pub entries: Vec<Entry>,
    pub computed: Computed,
    pub inherited: Vec<&'static str>,
    pub inherit: Inherit,
}

// The fields a utility writes, as bits: the padding sides (top, right, bottom, left), the margin sides in the same order
// shifted by four, then the gap, the background, the color, the main-axis and cross-axis alignment, the grow and shrink
// factors, and the width, height and their minimum and maximum. The M4-06 fields follow (the borders, the radius, the
// text size, the font weight, the opacity), then the transition groups, duration and easing.
const SIDE_TOP: u64 = 1;
const SIDE_RIGHT: u64 = 2;
const SIDE_BOTTOM: u64 = 4;
const SIDE_LEFT: u64 = 8;
const MARGIN_SHIFT: u64 = 4;
const GAP: u64 = 1 << 8;
const BACKGROUND: u64 = 1 << 9;
const COLOR: u64 = 1 << 10;
const JUSTIFY: u64 = 1 << 11;
const ITEMS: u64 = 1 << 12;
const GROW: u64 = 1 << 13;
const SHRINK: u64 = 1 << 14;
const WIDTH: u64 = 1 << 15;
const HEIGHT: u64 = 1 << 16;
const MIN_WIDTH: u64 = 1 << 17;
const MIN_HEIGHT: u64 = 1 << 18;
const MAX_WIDTH: u64 = 1 << 19;
const MAX_HEIGHT: u64 = 1 << 20;
const BORDER_TOP: u64 = 1 << 21;
const BORDER_RIGHT: u64 = 1 << 22;
const BORDER_BOTTOM: u64 = 1 << 23;
const BORDER_LEFT: u64 = 1 << 24;
const BORDER_COLOR: u64 = 1 << 25;
const RADIUS: u64 = 1 << 26;
const TEXT_SIZE: u64 = 1 << 27;
const FONT_WEIGHT: u64 = 1 << 28;
const OPACITY: u64 = 1 << 29;
const TRANSITION_GROUPS: u64 = 1 << 30;
const TRANSITION_DURATION: u64 = 1 << 31;
const TRANSITION_EASE: u64 = 1 << 32;
const TRANSLATE_X: u64 = 1 << 33;
const TRANSLATE_Y: u64 = 1 << 34;
const SCALE: u64 = 1 << 35;
const TRANSITION_DELAY: u64 = 1 << 36;
const SHADOW: u64 = 1 << 37;
const SHADOW_COLOR: u64 = 1 << 38;
const BG_LINEAR: u64 = 1 << 39;
const GRADIENT_FROM: u64 = 1 << 40;
const GRADIENT_VIA: u64 = 1 << 41;
const GRADIENT_TO: u64 = 1 << 42;
const ALIGN_SELF: u64 = 1 << 43;
const WRAP: u64 = 1 << 44;

/// The fields a utility writes, by its written name: `p` all sides, `px` left and right, `pt` the top, and likewise for
/// the margin `m*`; `gap`, `bg` and `fg`; the alignments, grow and shrink; the sizes; the borders (`border` all sides,
/// `border_x` left and right, `border_t` the top, ...); `border_color`; `rounded`; `text`; `font_weight`; `opacity`; `transition`, `duration`, `ease`.
fn writes(written: &str) -> u64 {
    match written {
        "gap" => GAP,
        "bg" => BACKGROUND,
        "fg" => COLOR,
        "justify_start" | "justify_center" | "justify_end" | "justify_between" => JUSTIFY,
        "items_start" | "items_center" | "items_end" => ITEMS,
        "grow" | "grow_0" => GROW,
        "shrink" | "shrink_0" => SHRINK,
        "w" => WIDTH,
        "h" => HEIGHT,
        "min_w" => MIN_WIDTH,
        "min_h" => MIN_HEIGHT,
        "max_w" => MAX_WIDTH,
        "max_h" => MAX_HEIGHT,
        "border" => BORDER_TOP | BORDER_RIGHT | BORDER_BOTTOM | BORDER_LEFT,
        "border_x" => BORDER_LEFT | BORDER_RIGHT,
        "border_y" => BORDER_TOP | BORDER_BOTTOM,
        "border_t" => BORDER_TOP,
        "border_r" => BORDER_RIGHT,
        "border_b" => BORDER_BOTTOM,
        "border_l" => BORDER_LEFT,
        "border_color" => BORDER_COLOR,
        "rounded" => RADIUS,
        "text" => TEXT_SIZE,
        "font_weight" => FONT_WEIGHT,
        "opacity" => OPACITY,
        "transition" => TRANSITION_GROUPS,
        "duration" => TRANSITION_DURATION,
        "ease" => TRANSITION_EASE,
        "translate_x" => TRANSLATE_X,
        "translate_y" => TRANSLATE_Y,
        "scale" => SCALE,
        "delay" => TRANSITION_DELAY,
        "shadow" => SHADOW,
        "shadow_color" => SHADOW_COLOR,
        "bg_linear" => BG_LINEAR,
        "from" => GRADIENT_FROM,
        "via" => GRADIENT_VIA,
        "to" => GRADIENT_TO,
        "self_auto" | "self_start" | "self_center" | "self_end" | "self_stretch" => ALIGN_SELF,
        "flex_wrap" | "flex_nowrap" => WRAP,
        _ => {
            let (shift, sides) = match written.as_bytes().first() {
                Some(b'p') => (0, &written[1..]),
                Some(b'm') => (MARGIN_SHIFT, &written[1..]),
                _ => unreachable!("`{written}` is not a utility of the table"),
            };
            let bits = match sides {
                "" => SIDE_TOP | SIDE_RIGHT | SIDE_BOTTOM | SIDE_LEFT,
                "x" => SIDE_LEFT | SIDE_RIGHT,
                "y" => SIDE_TOP | SIDE_BOTTOM,
                "t" => SIDE_TOP,
                "r" => SIDE_RIGHT,
                "b" => SIDE_BOTTOM,
                "l" => SIDE_LEFT,
                _ => unreachable!("`{written}` is not a utility of the table"),
            };
            bits << shift
        }
    }
}

/// The names of the animatable fields a utility writes, as `computed_json` names them with the sides suffixed (ADR 0068).
/// A utility that writes none of them (a flex factor, an alignment, a transition setting) has none.
pub(crate) fn field_names(written: &str) -> Vec<&'static str> {
    const FIELDS: [(u64, &str); 31] = [
        (SIDE_TOP, "padding_top"),
        (SIDE_RIGHT, "padding_right"),
        (SIDE_BOTTOM, "padding_bottom"),
        (SIDE_LEFT, "padding_left"),
        (SIDE_TOP << MARGIN_SHIFT, "margin_top"),
        (SIDE_RIGHT << MARGIN_SHIFT, "margin_right"),
        (SIDE_BOTTOM << MARGIN_SHIFT, "margin_bottom"),
        (SIDE_LEFT << MARGIN_SHIFT, "margin_left"),
        (GAP, "gap"),
        (BACKGROUND, "background"),
        (COLOR, "color"),
        (WIDTH, "width"),
        (HEIGHT, "height"),
        (MIN_WIDTH, "min_width"),
        (MIN_HEIGHT, "min_height"),
        (MAX_WIDTH, "max_width"),
        (MAX_HEIGHT, "max_height"),
        (BORDER_TOP, "border_top"),
        (BORDER_RIGHT, "border_right"),
        (BORDER_BOTTOM, "border_bottom"),
        (BORDER_LEFT, "border_left"),
        (BORDER_COLOR, "border_color"),
        (RADIUS, "radius"),
        (TEXT_SIZE, "text_size"),
        (OPACITY, "opacity"),
        (TRANSLATE_X, "translate_x"),
        (TRANSLATE_Y, "translate_y"),
        (SCALE, "scale"),
        (GRADIENT_FROM, "gradient_from"),
        (GRADIENT_VIA, "gradient_via"),
        (GRADIENT_TO, "gradient_to"),
    ];
    let mask = writes(written);
    FIELDS.iter().filter(|(bit, _)| mask & bit != 0).map(|(_, name)| *name).collect()
}

/// The named constant of a utility with the value `x`, if the package has one (the first in its order).
fn named(spec: &Spec, x: f64) -> Option<&'static str> {
    spec.named.iter().find(|(_, value)| *value == x).map(|(name, _)| *name)
}

impl Applied {
    /// The utility as the scene writes it: a named constant if its value has one (`rounded_sm`), else `p(2)` for a step,
    /// `p_px(7px)` for a free length, `bg(#1e293bff)` for a color, `font_weight(550)` or `opacity(37)` for an int.
    pub fn written(&self) -> String {
        let name = self.spec.written;
        match self.value {
            Value::Steps(n) => format!("{name}({n})"),
            Value::Pixels(x) => match named(&self.spec, f64::from(x)) {
                Some(constant) => constant.to_string(),
                None => format!("{name}_px({x}px)"),
            },
            Value::Color([r, g, b, a]) => format!("{name}(#{r:02x}{g:02x}{b:02x}{a:02x})"),
            Value::Int(n) => match named(&self.spec, n as f64) {
                Some(constant) => constant.to_string(),
                None => format!("{name}({n})"),
            },
            Value::Unit => name.to_string(),
        }
    }

    /// The amount of a spacing or size utility in logical pixels: a step is 4px.
    fn amount(&self) -> f32 {
        match self.value {
            Value::Steps(n) => n as f32 * 4.0,
            Value::Pixels(x) => x,
            Value::Color(_) | Value::Int(_) | Value::Unit => unreachable!("a color or constant utility has no amount"),
        }
    }
}

/// Folds the utilities in order into `start` (later wins), and marks each entry that a later one fully overrides. The text
/// color, text size and font weight are first taken from `parent` where the list does not write them (ADR 0033, point 8).
/// `named` holds the fields written by named properties, from `named_text_bits`: they count as written too.
pub fn fold(start: Computed, items: &[Item], parent: Inherit, state: State, named: u64) -> Folded {
    let mut leaves = Vec::new();
    flatten(items, state, true, &mut leaves);
    let masks: Vec<u64> = leaves.iter().map(|a| writes(a.spec.written)).collect();
    let overridden: Vec<bool> =
        (0..masks.len()).map(|i| masks[i] & !masks[i + 1..].iter().fold(0, |acc, m| acc | m) == 0).collect();
    let written = masks.iter().fold(0, |acc, m| acc | m) | named;
    let mut computed = start;
    let mut inherited = Vec::new();
    if written & COLOR == 0 {
        computed.color = parent.color.value;
        if parent.color.utility {
            inherited.push("color");
        }
    }
    if written & TEXT_SIZE == 0 {
        computed.text_size = parent.text_size.value;
        if parent.text_size.utility {
            inherited.push("text_size");
        }
    }
    if written & FONT_WEIGHT == 0 {
        computed.font_weight = parent.font_weight.value;
        if parent.font_weight.utility {
            inherited.push("font_weight");
        }
    }
    // The shadow colour and the gradient stops colour the shadow or gradient of the element wherever they are written, as
    // Tailwind's variables do: they are applied after every other utility (ADR 0070).
    let colours_a_layer = |a: &&Applied| matches!(a.spec.written, "shadow_color" | "from" | "via" | "to");
    for a in leaves.iter().filter(|a| !colours_a_layer(a)) {
        apply(&mut computed, a);
    }
    for a in leaves.iter().filter(|a| colours_a_layer(a)) {
        apply(&mut computed, a);
    }
    let mut next = 0;
    let entries = entries_of(items, state, true, &overridden, &mut next);
    let passes = |bit: u64, name: &'static str| written & bit != 0 || inherited.contains(&name);
    let inherit = Inherit {
        color: Passed { value: computed.color, utility: passes(COLOR, "color") },
        text_size: Passed { value: computed.text_size, utility: passes(TEXT_SIZE, "text_size") },
        font_weight: Passed { value: computed.font_weight, utility: passes(FONT_WEIGHT, "font_weight") },
    };
    Folded { entries, computed, inherited, inherit }
}

/// The utilities that apply, in order: the utilities of the list, and inside a modifier its utilities while the modifier
/// applies (`live` is false inside a modifier that does not).
fn flatten<'a>(items: &'a [Item], state: State, live: bool, out: &mut Vec<&'a Applied>) {
    for item in items {
        match item {
            Item::Utility(a) => {
                if live {
                    out.push(a);
                }
            }
            Item::Modifier(m) => flatten(&m.styles, state, live && m.kind.holds(state), out),
        }
    }
}

/// The entries of a list as the scene shows them. `overridden` holds one flag per applied utility, in `flatten` order,
/// and `next` counts them: an entry that does not apply is not overridden (it was not folded).
fn entries_of(items: &[Item], state: State, live: bool, overridden: &[bool], next: &mut usize) -> Vec<Entry> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let entry = match item {
            Item::Utility(a) => {
                let over = live && {
                    *next += 1;
                    overridden[*next - 1]
                };
                Entry {
                    variant: a.spec.variant,
                    written: a.written(),
                    overridden: over,
                    active: None,
                    styles: Vec::new(),
                }
            }
            Item::Modifier(m) => {
                let on = live && m.kind.holds(state);
                let first = *next;
                let styles = entries_of(&m.styles, state, on, overridden, next);
                let folded = &overridden[first..*next];
                let over = on && !folded.is_empty() && folded.iter().all(|o| *o);
                Entry {
                    variant: m.kind.variant(),
                    written: m.kind.written().to_string(),
                    overridden: over,
                    active: Some(on),
                    styles,
                }
            }
        };
        out.push(entry);
    }
    out
}

/// Whether a list has a modifier of `kind` (any kind for `None`), also inside another modifier.
fn has_modifier(items: &[Item], kind: Option<ModifierKind>) -> bool {
    items.iter().any(|item| match item {
        Item::Utility(_) => false,
        Item::Modifier(m) => kind.is_none_or(|k| k == m.kind) || has_modifier(&m.styles, kind),
    })
}

/// Whether the style of a node has a modifier of `kind` (any kind for `None`): a node that has one can change its look
/// when its state changes (ADR 0033, point 5). A `hover` or `pressed` block (M6, ADR 0076) is one too.
pub fn node_has_modifier(node: &Node, kind: Option<ModifierKind>) -> bool {
    let block = |label: &str, block_kind: ModifierKind| {
        node.props.iter().any(|(l, _)| &**l == label) && kind.is_none_or(|k| k == block_kind)
    };
    has_modifier(&node_items(node), kind)
        || block("hover", ModifierKind::Hover)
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

/// Writes one utility into the computed values.
fn apply(c: &mut Computed, a: &Applied) {
    let mask = writes(a.spec.written);
    match a.value {
        Value::Color(color) => {
            if mask & SHADOW_COLOR != 0 {
                if let Some(shadow) = c.shadow.as_mut() {
                    for layer in &mut shadow.layers[..shadow.count] {
                        layer.color = color;
                    }
                }
            }
            if mask & GRADIENT_FROM != 0 {
                if let Some(gradient) = c.gradient.as_mut() {
                    gradient.from = color;
                }
            }
            if mask & GRADIENT_VIA != 0 {
                if let Some(gradient) = c.gradient.as_mut() {
                    gradient.via = Some(color);
                }
            }
            if mask & GRADIENT_TO != 0 {
                if let Some(gradient) = c.gradient.as_mut() {
                    gradient.to = color;
                }
            }
            if mask & BACKGROUND != 0 {
                c.background = color;
            }
            if mask & COLOR != 0 {
                c.color = color;
            }
            if mask & BORDER_COLOR != 0 {
                c.border_color = Some(color);
            }
        }
        Value::Unit => match a.spec.written {
            "justify_start" => c.justify = Justify::Start,
            "justify_center" => c.justify = Justify::Center,
            "justify_end" => c.justify = Justify::End,
            "justify_between" => c.justify = Justify::Between,
            "items_start" => c.items = Align::Start,
            "items_center" => c.items = Align::Center,
            "items_end" => c.items = Align::End,
            "self_auto" => c.align_self = None,
            "self_start" => c.align_self = Some(Align::Start),
            "self_center" => c.align_self = Some(Align::Center),
            "self_end" => c.align_self = Some(Align::End),
            "self_stretch" => c.align_self = Some(Align::Stretch),
            "flex_wrap" => c.wrap = true,
            "flex_nowrap" => c.wrap = false,
            "grow" => c.grow = 1.0,
            "grow_0" => c.grow = 0.0,
            "shrink" => c.shrink = 1.0,
            "shrink_0" => c.shrink = 0.0,
            other => unreachable!("`{other}` is not a constant utility"),
        },
        Value::Int(n) => {
            if mask & SHADOW != 0 {
                c.shadow = shadow_layers(n);
            }
            if mask & BG_LINEAR != 0 {
                let direction = n as u8;
                c.gradient = Some(match c.gradient {
                    Some(gradient) => Gradient { direction, ..gradient },
                    None => Gradient { direction, from: [0; 4], via: None, to: [0; 4] },
                });
            }
            if mask & TRANSITION_DELAY != 0 {
                c.transition.delay_ms = n;
            }
            if mask & OPACITY != 0 {
                c.opacity = (n as f32 / 100.0).clamp(0.0, 1.0);
            }
            if mask & FONT_WEIGHT != 0 {
                c.font_weight = n;
            }
            if mask & TRANSITION_GROUPS != 0 {
                c.transition.groups = n as u32;
            }
            if mask & TRANSITION_DURATION != 0 {
                c.transition.duration_ms = n;
            }
            if mask & TRANSITION_EASE != 0 {
                c.transition.easing = Easing::from_int(n);
            }
            if mask & SCALE != 0 {
                c.scale = (n as f32 / 100.0).max(0.0);
            }
        }
        Value::Steps(_) | Value::Pixels(_) => {
            let amount = a.amount();
            if mask & TRANSLATE_X != 0 {
                c.translate[0] = amount;
            }
            if mask & TRANSLATE_Y != 0 {
                c.translate[1] = amount;
            }
            if mask & GAP != 0 {
                c.gap = amount;
            }
            for side in 0..4 {
                let bit = 1 << side;
                if mask & bit != 0 {
                    c.padding[side] = amount;
                }
                if mask & (bit << MARGIN_SHIFT) != 0 {
                    c.margin[side] = amount;
                }
            }
            if mask & WIDTH != 0 {
                c.width = Some(amount);
            }
            if mask & HEIGHT != 0 {
                c.height = Some(amount);
            }
            if mask & MIN_WIDTH != 0 {
                c.min_width = Some(amount);
            }
            if mask & MIN_HEIGHT != 0 {
                c.min_height = Some(amount);
            }
            if mask & MAX_WIDTH != 0 {
                c.max_width = Some(amount);
            }
            if mask & MAX_HEIGHT != 0 {
                c.max_height = Some(amount);
            }
            for (side, width) in c.border.iter_mut().enumerate() {
                if mask & (BORDER_TOP << side) != 0 {
                    *width = amount;
                }
            }
            if mask & RADIUS != 0 {
                c.radius = amount;
            }
            if mask & TEXT_SIZE != 0 {
                c.text_size = amount;
            }
        }
    }
}

/// The entries of a `style` value (a list of `Style`), in order. A value that is not a known utility is skipped.
pub fn items_of(list: &Owned) -> Vec<Item> {
    (0..list.array_len()).filter_map(|i| item_one(&list.element(i))).collect()
}

/// The entries of the `style` prop of a node, or none.
pub fn node_items(node: &Node) -> Vec<Item> {
    match node.props.iter().find(|(label, _)| &**label == "style") {
        Some((_, list)) => items_of(list),
        None => Vec::new(),
    }
}

fn item_one(value: &Owned) -> Option<Item> {
    let spec = *UTILITIES.get(value.tag() as usize)?;
    if spec.payload == Payload::Styles {
        let kind = match spec.written {
            "hover" => ModifierKind::Hover,
            "pressed" => ModifierKind::Pressed,
            "starting" => ModifierKind::Starting,
            "exiting" => ModifierKind::Exiting,
            _ => return None,
        };
        let list = value.payload().into_iter().next()?;
        return Some(Item::Modifier(Modifier { kind, styles: items_of(&list) }));
    }
    applied_one(value).map(Item::Utility)
}

fn applied_one(value: &Owned) -> Option<Applied> {
    let spec = *UTILITIES.get(value.tag() as usize)?;
    if spec.payload == Payload::None {
        return Some(Applied { spec, value: Value::Unit });
    }
    let arg = value.payload().into_iter().next()?;
    let value = match spec.payload {
        Payload::None | Payload::Styles => unreachable!("handled by the callers"),
        Payload::Size => {
            let size = arg.payload().into_iter().next()?;
            match arg.tag() {
                0 => Value::Steps(size.words()[0] as i64),
                1 => Value::Pixels(f64::from_bits(size.words()[0]) as f32),
                _ => return None,
            }
        }
        Payload::Color => Value::Color((arg.words()[0] as u32).to_le_bytes()),
        Payload::Length => Value::Pixels(f64::from_bits(arg.words()[0]) as f32),
        Payload::Int => Value::Int(arg.words()[0] as i64),
        Payload::Duration => Value::Int((arg.words()[0] as i64).max(0)),
    };
    Some(Applied { spec, value })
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

/// The text values a node sets with named properties (M6, ADR 0076): they count as written, so the parent's values do not
/// replace them and the children inherit them.
fn named_text_bits(props: &[(Rc<str>, Owned)]) -> u64 {
    let mut bits = 0;
    if crate::prop(props, "color").is_some() {
        bits |= COLOR;
    }
    if crate::prop(props, "size").is_some() {
        bits |= TEXT_SIZE;
    }
    if crate::prop(props, "weight").is_some() {
        bits |= FONT_WEIGHT;
    }
    bits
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

/// The start values of an element, before the utilities of its `style` list: nothing is padded, margined, backgrounded or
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
    Some(fold(start, &node_items(node), parent, state, named_text_bits(&props)))
}

/// The `#rrggbbaa` text of a color.
pub fn hex(color: [u8; 4]) -> String {
    let [r, g, b, a] = color;
    format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The source text of `kachel/style` (the file the standard library embeds).
    fn style_source() -> &'static str {
        include_str!("../../kachel-std/kachel/style/style.kl")
    }

    /// The variants of `pub enum Style` in the package source, in order, and the names of its `pub fn`s and `pub let`s.
    fn source_variants_and_functions() -> (Vec<String>, Vec<String>) {
        let text = style_source();
        let body = text
            .split("pub enum Style")
            .nth(1)
            .and_then(|rest| rest.split("\nend").next())
            .expect("the package declares `pub enum Style`");
        let variants = body
            .lines()
            .skip(1)
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|l| l.split('(').next().unwrap_or(l).to_string())
            .collect();
        let functions = text
            .lines()
            .filter_map(|l| l.strip_prefix("pub fn ").or_else(|| l.strip_prefix("pub let ")))
            .filter_map(|rest| rest.split(['(', ':']).next())
            .map(str::to_string)
            .collect();
        (variants, functions)
    }

    /// The table has the variants of `Style` in order, and every one of its written names is a function of the package, or
    /// a function with the `_px` suffix (`text` is `text_px(l)`, and its named constants are constants of the package).
    /// A variant whose values are all named constants (`Transition`, `Ease`) has no function: its written name is never
    /// shown, and no number reaches the public API.
    /// The variants that are built only from their named constants.
    const NAMED_ONLY: &[&str] = &["Transition", "Ease", "BgLinear"];

    #[test]
    fn table_matches_the_style_enum_and_its_functions() {
        let (variants, functions) = source_variants_and_functions();
        let table: Vec<&str> = UTILITIES.iter().map(|s| s.variant).collect();
        assert_eq!(table, variants, "the table must list the variants of `Style` in order");
        for spec in UTILITIES {
            assert!(
                functions.iter().any(|f| f == spec.written || *f == format!("{}_px", spec.written))
                    || NAMED_ONLY.contains(&spec.variant),
                "`{}` is not a function of kachel/style",
                spec.written
            );
            for (name, _) in spec.named {
                assert!(functions.iter().any(|f| f == name), "`{name}` is not a constant of kachel/style");
            }
        }
    }

    /// A fold with no parent.
    fn fold0(start: Computed, applied: &[Applied]) -> Folded {
        fold(start, &utilities(applied), Inherit::default(), State::default(), 0)
    }

    fn utilities(applied: &[Applied]) -> Vec<Item> {
        applied.iter().cloned().map(Item::Utility).collect()
    }

    fn hover(styles: Vec<Item>) -> Item {
        Item::Modifier(Modifier { kind: ModifierKind::Hover, styles })
    }

    fn pressed(styles: Vec<Item>) -> Item {
        Item::Modifier(Modifier { kind: ModifierKind::Pressed, styles })
    }

    /// A fold of a list with modifiers, in the given state.
    fn fold_with(items: &[Item], state: State) -> Folded {
        fold(NONE, items, Inherit::default(), state, 0)
    }

    const HOVERED: State = State { hovered: true, pressed: false, starting: false, exiting: false };
    const PRESSED: State = State { hovered: true, pressed: true, starting: false, exiting: false };

    /// `hover` writes its utilities while the node is hovered, and nothing otherwise; the entry is listed either way, with
    /// `active` telling which.
    #[test]
    fn a_hover_applies_only_while_hovered() {
        let items = [utilities(&[app("p", steps(1))])[0].clone(), hover(utilities(&[app("p", steps(3))]))];
        let idle = fold_with(&items, State::default());
        assert_eq!(idle.computed.padding, [4.0; 4], "the hover writes nothing while idle");
        assert_eq!(idle.entries[1].active, Some(false));
        assert_eq!(idle.entries[1].written, "hover");
        assert_eq!(idle.entries[1].styles[0].written, "p(3)");
        assert!(!idle.entries[1].styles[0].overridden, "nothing folded, nothing overridden");
        assert!(!idle.entries[1].overridden);
        assert!(!idle.entries[0].overridden, "a later utility that does not apply does not override");
        let on = fold_with(&items, HOVERED);
        assert_eq!(on.computed.padding, [12.0; 4]);
        assert_eq!(on.entries[1].active, Some(true));
        assert!(on.entries[0].overridden, "the hovered p(3) overrides the p(1) before it");
        assert!(!on.entries[1].overridden, "its only utility is overridden by nothing, so the hover is not overridden");
    }

    /// A modifier is folded at its position: a utility after it, or in the same list, wins over it.
    #[test]
    fn a_later_utility_wins_over_a_modifier_before_it() {
        let items = [hover(utilities(&[app("p", steps(3))])), utilities(&[app("p", steps(1))])[0].clone()];
        let f = fold_with(&items, HOVERED);
        assert_eq!(f.computed.padding, [4.0; 4]);
        assert!(f.entries[0].overridden, "the hover is fully overridden by the later p");
        assert!(!f.entries[1].overridden);
    }

    /// `pressed` follows the pressed state, not the hovered one; a nested modifier applies only while both hold.
    #[test]
    fn pressed_and_nested_modifiers_need_their_states() {
        let nested = hover(vec![pressed(utilities(&[app("bg", Value::Color([1, 2, 3, 4]))]))]);
        let hovered_only = fold_with(std::slice::from_ref(&nested), HOVERED);
        assert_eq!(hovered_only.computed.background, [0; 4], "the inner pressed does not apply");
        assert_eq!(hovered_only.entries[0].active, Some(true));
        assert_eq!(hovered_only.entries[0].styles[0].active, Some(false));
        let both = fold_with(std::slice::from_ref(&nested), PRESSED);
        assert_eq!(both.computed.background, [1, 2, 3, 4]);
        assert_eq!(both.entries[0].styles[0].written, "pressed");
        assert_eq!(both.entries[0].styles[0].active, Some(true));
        let only_pressed = fold_with(&[pressed(vec![])], PRESSED);
        assert!(!only_pressed.entries[0].overridden, "an empty modifier overrides nothing");
    }

    /// A modifier inside a modifier that does not apply is not folded, though its own state holds.
    #[test]
    fn a_modifier_inside_an_inactive_one_does_not_apply() {
        let items = [hover(vec![pressed(utilities(&[app("gap", steps(2))]))])];
        let f = fold_with(&items, State { hovered: false, pressed: true, starting: false, exiting: false });
        assert_eq!(f.computed.gap, 0.0);
        assert_eq!(f.entries[0].active, Some(false));
        assert_eq!(f.entries[0].styles[0].active, Some(false));
        assert!(!f.entries[0].styles[0].styles[0].overridden);
    }

    fn starting(styles: Vec<Item>) -> Item {
        Item::Modifier(Modifier { kind: ModifierKind::Starting, styles })
    }

    fn exiting(styles: Vec<Item>) -> Item {
        Item::Modifier(Modifier { kind: ModifierKind::Exiting, styles })
    }

    /// `starting` and `exiting` write nothing in a normal fold, and each applies only in its own state (#112).
    #[test]
    fn starting_and_exiting_apply_only_in_their_state() {
        let items = [starting(utilities(&[app("p", steps(3))])), exiting(utilities(&[app("p", steps(5))]))];
        let idle = fold_with(&items, State::default());
        assert_eq!(
            idle.computed.padding,
            fold_with(&[], State::default()).computed.padding,
            "nothing in a normal fold"
        );
        let from = fold_with(&items, State { starting: true, ..State::default() });
        assert_eq!(from.computed.padding, [12.0; 4], "the starting values");
        let to = fold_with(&items, State { exiting: true, ..State::default() });
        assert_eq!(to.computed.padding, [20.0; 4], "the exiting values");
    }

    /// The inherited color of a parent counts only the utilities that apply: an idle `hover(fg)` does not stop the child
    /// from taking the parent's color.
    #[test]
    fn an_inactive_modifier_does_not_stop_inheritance() {
        let parent = fold_with(&[hover(utilities(&[app("fg", Value::Color([9, 9, 9, 9]))]))], State::default());
        let child = fold(NONE, &[], parent.inherit, State::default(), 0);
        assert_eq!(child.computed.color, DEFAULT_COLOR, "no color flows from an idle hover");
        let hovered = fold_with(&[hover(utilities(&[app("fg", Value::Color([9, 9, 9, 9]))]))], HOVERED);
        let child = fold(NONE, &[], hovered.inherit, State::default(), 0);
        assert_eq!(child.computed.color, [9, 9, 9, 9]);
    }

    /// The translate, scale and delay utilities fold into the computed values and the transition; a negative step is a
    /// direction (`translate_x(-1)` moves left), a negative scale is 0 and a negative delay is 0ms (`delay_0`). The
    /// transition groups are named as written (`transition_transform` for 8).
    #[test]
    fn translate_scale_and_delay_fold_into_the_computed_values() {
        let f = fold0(
            EMPTY,
            &[
                app("translate_x", steps(-1)),
                app("translate_y", Value::Pixels(7.0)),
                app("scale", Value::Int(95)),
                app("delay", Value::Int(100)),
            ],
        );
        assert_eq!(f.computed.translate, [-4.0, 7.0]);
        assert!((f.computed.scale - 0.95).abs() < 1e-6);
        assert_eq!(f.computed.transition.delay_ms, 100);
        assert_eq!(f.entries[0].written, "translate_x(-1)");
        assert_eq!(f.entries[1].written, "translate_y_px(7px)");
        assert_eq!(f.entries[2].written, "scale_95");
        assert_eq!(f.entries[3].written, "delay_100");
        assert_eq!(fold0(EMPTY, &[app("scale", Value::Int(-3))]).computed.scale, 0.0);
        assert_eq!(fold0(EMPTY, &[app("delay", Value::Int(0))]).entries[0].written, "delay_0");
        assert_eq!(fold0(EMPTY, &[app("transition", Value::Int(8))]).entries[0].written, "transition_transform");
        assert_eq!(fold0(EMPTY, &[app("transition", Value::Int(31))]).entries[0].written, "transition_all");
    }

    /// `transition_colors`, `duration_200` and `ease_out` fold into one transition; the scene names them as written. An
    /// element with none has no transition: no group, 150ms and the default curve.
    #[test]
    fn transition_utilities_fold_into_the_transition() {
        let f = fold0(
            EMPTY,
            &[app("transition", Value::Int(1)), app("duration", Value::Int(200)), app("ease", Value::Int(2))],
        );
        assert_eq!(f.computed.transition, Transition { groups: 1, duration_ms: 200, easing: Easing::Out, delay_ms: 0 });
        assert_eq!(f.entries[0].written, "transition_colors");
        assert_eq!(f.entries[1].written, "duration_200");
        assert_eq!(f.entries[2].written, "ease_out");
        assert_eq!(fold0(EMPTY, &[]).computed.transition, NO_TRANSITION);
        assert_eq!(NO_TRANSITION.duration_ms, 150);
        assert_eq!(NO_TRANSITION.easing.bezier(), Some([0.4, 0.0, 0.2, 1.0]));
    }

    /// A shadow step folds into its layers, from the Tailwind v4 values; `shadow_none` is no shadow.
    #[test]
    fn shadow_steps_fold_into_their_layers() {
        let f = fold0(NONE, &[app("shadow", Value::Int(4))]);
        let shadow = f.computed.shadow.expect("shadow_md has layers");
        assert_eq!(shadow.count, 2);
        assert_eq!(
            shadow.list()[0],
            ShadowLayer { x: 0.0, y: 4.0, blur: 6.0, spread: -1.0, color: [0, 0, 0, 26] },
            "the first layer of shadow_md"
        );
        assert_eq!(shadow.list()[1].blur, 4.0);
        assert_eq!(fold0(NONE, &[app("shadow", Value::Int(7))]).computed.shadow.map(|s| s.count), Some(1));
        assert_eq!(fold0(NONE, &[app("shadow", Value::Int(0))]).computed.shadow, None, "shadow_none");
    }

    /// `shadow_color` replaces the colour of every layer of the shadow before it.
    #[test]
    fn shadow_color_colours_every_layer_before_it() {
        let f = fold0(NONE, &[app("shadow", Value::Int(5)), app("shadow_color", Value::Color([37, 99, 235, 128]))]);
        let shadow = f.computed.shadow.expect("a shadow");
        assert!(shadow.list().iter().all(|layer| layer.color == [37, 99, 235, 128]));
    }

    /// `bg_linear_*` sets the direction; the stops follow it, and a missing stop is transparent.
    #[test]
    fn gradient_stops_fold_after_their_direction() {
        let red = [255, 0, 0, 255];
        let blue = [0, 0, 255, 255];
        let f = fold0(
            NONE,
            &[app("bg_linear", Value::Int(2)), app("from", Value::Color(red)), app("to", Value::Color(blue))],
        );
        assert_eq!(f.computed.gradient, Some(Gradient { direction: 2, from: red, via: None, to: blue }));
        let via = fold0(
            NONE,
            &[app("bg_linear", Value::Int(4)), app("from", Value::Color(red)), app("via", Value::Color(blue))],
        );
        assert_eq!(
            via.computed.gradient,
            Some(Gradient { direction: 4, from: red, via: Some(blue), to: [0; 4] }),
            "the missing `to` is transparent"
        );
        assert_eq!(direction_name(2), "to_r");
        assert_eq!(direction_name(7), "to_tl");
    }

    fn steps(n: i64) -> Value {
        Value::Steps(n)
    }

    fn spec(written: &str) -> Spec {
        *UTILITIES.iter().find(|s| s.written == written).expect("a utility of the table")
    }

    fn app(written: &str, value: Value) -> Applied {
        Applied { spec: spec(written), value }
    }

    const EMPTY: Computed = NONE;

    /// `s.p(2)` is 8px on every side; the entry is not overridden when nothing follows it.
    #[test]
    fn p_is_steps_of_four_on_every_side() {
        let f = fold0(EMPTY, &[app("p", steps(2))]);
        assert_eq!(f.computed.padding, [8.0, 8.0, 8.0, 8.0]);
        assert_eq!(f.entries[0].written, "p(2)");
        assert!(!f.entries[0].overridden);
    }

    /// Later wins: `[s.p(1), s.p(3)]` is 12px, and the first entry is overridden.
    #[test]
    fn later_wins_and_the_earlier_full_write_is_overridden() {
        let f = fold0(EMPTY, &[app("p", steps(1)), app("p", steps(3))]);
        assert_eq!(f.computed.padding, [12.0; 4]);
        assert_eq!(f.entries.iter().map(|e| e.overridden).collect::<Vec<_>>(), vec![true, false]);
    }

    /// `[s.px(1), s.p(2)]`: `px` writes left and right, `p` writes them again, so `px` is overridden.
    #[test]
    fn a_partial_write_is_overridden_only_when_all_its_sides_are_written_again() {
        let f = fold0(EMPTY, &[app("px", steps(1)), app("p", steps(2))]);
        assert_eq!(f.computed.padding, [8.0; 4]);
        assert_eq!(f.entries.iter().map(|e| e.overridden).collect::<Vec<_>>(), vec![true, false]);
        // `[s.pt(1), s.px(2)]`: the top is not written again, so `pt` stays.
        let g = fold0(EMPTY, &[app("pt", steps(1)), app("px", steps(2))]);
        assert_eq!(g.computed.padding, [4.0, 8.0, 0.0, 8.0]);
        assert!(!g.entries[0].overridden);
    }

    /// A free length is in pixels, and the margin is a separate field.
    #[test]
    fn free_lengths_and_margins() {
        let f = fold0(EMPTY, &[app("p", Value::Pixels(7.0)), app("mt", steps(2))]);
        assert_eq!(f.computed.padding, [7.0; 4]);
        assert_eq!(f.computed.margin, [8.0, 0.0, 0.0, 0.0]);
        assert_eq!(f.entries[0].written, "p_px(7px)");
    }

    /// `gap` sets the gap; `bg` and `fg` set the colors.
    #[test]
    fn gap_and_colors() {
        let red = [0xef, 0x44, 0x44, 0xff];
        let f =
            fold0(EMPTY, &[app("gap", steps(1)), app("bg", Value::Color(red)), app("fg", Value::Color([1, 2, 3, 4]))]);
        assert_eq!(f.computed.gap, 4.0);
        assert_eq!(f.computed.background, red);
        assert_eq!(f.computed.color, [1, 2, 3, 4]);
        assert_eq!(f.entries[1].written, "bg(#ef4444ff)");
    }

    fn unit(written: &str) -> Applied {
        app(written, Value::Unit)
    }

    /// The alignments are the last one written: `[s.justify_start, s.justify_between]` is between, and the first is
    /// overridden. The cross axis is separate from the main axis.
    #[test]
    fn justify_and_items_are_set_by_the_last_one() {
        let f = fold0(NONE, &[unit("justify_start"), unit("justify_between"), unit("items_end")]);
        assert_eq!(f.computed.justify, Justify::Between);
        assert_eq!(f.computed.items, Align::End);
        assert_eq!(f.entries.iter().map(|e| e.overridden).collect::<Vec<_>>(), vec![true, false, false]);
        assert_eq!(f.entries[2].written, "items_end");
    }

    /// `grow` and `shrink` set the factors to 1 and `_0` to 0; the start values are taffy's defaults (no grow, shrink 1).
    #[test]
    fn grow_and_shrink_factors() {
        let start = fold0(NONE, &[]);
        assert_eq!((start.computed.grow, start.computed.shrink), (0.0, 1.0));
        let f = fold0(NONE, &[unit("grow"), unit("grow_0"), unit("shrink_0")]);
        assert_eq!((f.computed.grow, f.computed.shrink), (0.0, 0.0));
        assert!(f.entries[0].overridden && !f.entries[1].overridden);
    }

    /// Sizes are logical pixels: `w(4)` is 16px, `min_w_px` a free length. `min_w` writes the minimum width only, and
    /// not the margin although its name starts with `m`.
    #[test]
    fn sizes_are_written_and_do_not_touch_the_margin() {
        let f = fold0(NONE, &[app("w", steps(4)), app("min_w", Value::Pixels(50.0)), app("max_h", steps(2))]);
        assert_eq!(f.computed.width, Some(16.0));
        assert_eq!(f.computed.min_width, Some(50.0));
        assert_eq!(f.computed.max_height, Some(8.0));
        assert_eq!((f.computed.height, f.computed.min_height, f.computed.max_width), (None, None, None));
        assert_eq!(f.computed.margin, [0.0; 4]);
        assert_eq!(f.entries[1].written, "min_w_px(50px)");
        let g = fold0(NONE, &[app("min_w", steps(2))]);
        assert_eq!(g.computed.margin, [0.0; 4]);
        assert_eq!(g.computed.min_width, Some(8.0));
    }

    /// A named constant is its written name: `rounded_sm` and `rounded` are both 4px, the first one wins; `border_0` is
    /// 0px. A value without a name is `_px`, and an int is written in brackets.
    #[test]
    fn written_names_prefer_the_named_constants() {
        let rounded = |x: f32| app("rounded", Value::Pixels(x));
        assert_eq!(rounded(4.0).written(), "rounded_sm");
        assert_eq!(rounded(9999.0).written(), "rounded_full");
        assert_eq!(rounded(5.0).written(), "rounded_px(5px)");
        assert_eq!(app("border", Value::Pixels(0.0)).written(), "border_0");
        assert_eq!(app("border_t", Value::Pixels(3.0)).written(), "border_t_px(3px)");
        assert_eq!(app("font_weight", Value::Int(700)).written(), "font_bold");
        assert_eq!(app("font_weight", Value::Int(550)).written(), "font_weight(550)");
        assert_eq!(app("opacity", Value::Int(37)).written(), "opacity(37)");
        assert_eq!(app("border_color", Value::Color([1, 2, 3, 4])).written(), "border_color(#01020304)");
        assert_eq!(app("text", Value::Pixels(15.0)).written(), "text_px(15px)");
    }

    /// `border_x` writes the left and right widths, `border_t` the top; the rest is 0.
    #[test]
    fn borders_by_side_and_color_defaults_to_the_text_color() {
        let f = fold0(NONE, &[app("border_x", Value::Pixels(1.0)), app("border_t", Value::Pixels(3.0))]);
        assert_eq!(f.computed.border, [3.0, 1.0, 0.0, 1.0]);
        assert_eq!(f.computed.border_color, None, "the text color is the default");
        assert_eq!(f.entries[0].written, "border_x");
        let g = fold0(NONE, &[app("border", Value::Pixels(2.0)), app("border_color", Value::Color([9, 8, 7, 255]))]);
        assert_eq!(g.computed.border, [2.0; 4]);
        assert_eq!(g.computed.border_color, Some([9, 8, 7, 255]));
        assert!(!g.entries[0].overridden && !g.entries[1].overridden);
        let h = fold0(NONE, &[app("border", Value::Pixels(2.0)), app("border_x", Value::Pixels(0.0))]);
        assert_eq!(h.computed.border, [2.0, 0.0, 2.0, 0.0]);
        assert!(!h.entries[0].overridden, "border_x does not write top and bottom");
    }

    /// The radius, the text size and the font weight are the last one written; the opacity is percent.
    #[test]
    fn radius_text_size_weight_and_opacity_are_set_by_the_last_one() {
        let f = fold0(NONE, &[app("rounded", Value::Pixels(4.0)), app("rounded", Value::Pixels(9999.0))]);
        assert_eq!(f.computed.radius, 9999.0);
        assert!(f.entries[0].overridden);
        let g = fold0(NONE, &[app("text", Value::Pixels(12.0)), app("font_weight", Value::Int(700))]);
        assert_eq!((g.computed.text_size, g.computed.font_weight), (12.0, 700));
        let h = fold0(NONE, &[app("opacity", Value::Int(50)), app("opacity", Value::Int(20))]);
        assert!((h.computed.opacity - 0.2).abs() < 1e-6);
        assert!(h.entries[0].overridden);
        assert_eq!(fold0(NONE, &[]).computed.opacity, 1.0);
    }

    /// A child takes the text color, size and weight of a parent whose values came from utilities, and says so in
    /// `inherited`; its own utility for the same field wins.
    #[test]
    fn children_inherit_color_text_size_and_weight_from_utilities() {
        let parent = fold0(NONE, &[app("fg", Value::Color([1, 2, 3, 4])), app("text", Value::Pixels(14.0))]);
        assert_eq!(parent.inherited, Vec::<&str>::new());
        assert_eq!(parent.inherit.color, Passed { value: [1, 2, 3, 4], utility: true });
        assert_eq!(parent.inherit.text_size, Passed { value: 14.0, utility: true });
        assert_eq!(parent.inherit.font_weight, Passed { value: 400, utility: false }, "the parent sets no weight");
        let child = fold(NONE, &[], parent.inherit, State::default(), 0);
        assert_eq!(child.computed.color, [1, 2, 3, 4]);
        assert_eq!(child.computed.text_size, 14.0);
        assert_eq!(child.inherited, vec!["color", "text_size"]);
        assert_eq!(
            child.inherit.font_weight,
            Passed { value: 400, utility: false },
            "a child without a weight passes none on"
        );
        let own = fold(NONE, &utilities(&[app("fg", Value::Color([5, 6, 7, 8]))]), parent.inherit, State::default(), 0);
        assert_eq!(own.computed.color, [5, 6, 7, 8]);
        assert_eq!(own.inherited, vec!["text_size"]);
    }

    /// A root default is passed on as the parent's computed value, but it is not listed as inherited: no utility sets it.
    #[test]
    fn a_root_default_is_passed_on_but_not_listed_as_inherited() {
        let parent = fold0(NONE, &[]);
        assert_eq!(parent.inherit, Inherit::default());
        let child = fold(NONE, &[], parent.inherit, State::default(), 0);
        assert_eq!(child.computed.color, [0xff, 0xff, 0xff, 0xff]);
        assert_eq!(child.computed.text_size, 14.0);
        assert!(child.inherited.is_empty());
    }

    /// A value inherited from a grandparent is passed on by the parent, and listed as inherited there too.
    #[test]
    fn inherited_values_pass_on_down_the_tree() {
        let top = fold0(NONE, &[app("font_weight", Value::Int(700))]);
        let middle = fold(NONE, &[], top.inherit, State::default(), 0);
        assert_eq!(middle.inherited, vec!["font_weight"]);
        let bottom = fold(NONE, &[], middle.inherit, State::default(), 0);
        assert_eq!(bottom.computed.font_weight, 700);
        assert_eq!(bottom.inherited, vec!["font_weight"]);
    }

    /// Every computed field, with a change of it from `NONE` (the field alone differs), and whether it is a layout field
    /// (ADR 0064). The table lists the 23 fields of `Computed`; `layout_eq` names each one, so a new field is classified there.
    #[test]
    fn a_named_color_is_written_and_inherited() {
        let start = Computed { color: [1, 2, 3, 4], ..NONE };
        let parent = fold(start, &[], Inherit::default(), State::default(), COLOR);
        assert_eq!(parent.inherit.color, Passed { value: [1, 2, 3, 4], utility: true });
        let child = fold(NONE, &[], parent.inherit, State::default(), 0);
        assert_eq!(child.computed.color, [1, 2, 3, 4]);
        assert_eq!(child.inherited, vec!["color"]);
    }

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
            ("shadow", |c| c.shadow = shadow_layers(3), false),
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
    #[test]
    fn shadow_colour_and_stops_apply_wherever_they_are_written() {
        let blue = [37, 99, 235, 128];
        let before = fold0(NONE, &[app("shadow_color", Value::Color(blue)), app("shadow", Value::Int(5))]);
        let after = fold0(NONE, &[app("shadow", Value::Int(5)), app("shadow_color", Value::Color(blue))]);
        assert_eq!(before.computed.shadow, after.computed.shadow);
        let red = [255, 0, 0, 255];
        let first = fold0(NONE, &[app("from", Value::Color(red)), app("bg_linear", Value::Int(2))]);
        let last = fold0(NONE, &[app("bg_linear", Value::Int(2)), app("from", Value::Color(red))]);
        assert_eq!(first.computed.gradient, last.computed.gradient);
    }

    /// `self_*` aligns the child on its own, and `self_auto` gives the choice back to the container (none is set): the
    /// last one written is the one that holds.
    #[test]
    fn self_utilities_set_the_child_alignment_and_the_last_one_holds() {
        let f = fold0(NONE, &[unit("self_center")]);
        assert_eq!(f.computed.align_self, Some(Align::Center));
        assert_eq!(f.entries[0].written, "self_center");
        let auto = fold0(NONE, &[unit("self_start"), unit("self_auto")]);
        assert_eq!(auto.computed.align_self, None);
        assert_eq!(auto.entries.iter().map(|e| e.overridden).collect::<Vec<_>>(), vec![true, false]);
        let stretch = fold0(NONE, &[unit("self_end"), unit("self_stretch")]);
        assert_eq!(stretch.computed.align_self, Some(Align::Stretch));
        assert_eq!(fold0(NONE, &[]).computed.align_self, None, "a child is auto by default");
    }

    /// `flex_wrap` lets the line break; `flex_nowrap` writes it back, and the last one holds.
    #[test]
    fn flex_wrap_and_flex_nowrap_set_the_wrap_and_the_last_one_holds() {
        assert!(!fold0(NONE, &[]).computed.wrap, "a container does not wrap by default");
        let f = fold0(NONE, &[unit("flex_wrap")]);
        assert!(f.computed.wrap);
        assert_eq!(f.entries[0].written, "flex_wrap");
        let back = fold0(NONE, &[unit("flex_wrap"), unit("flex_nowrap")]);
        assert!(!back.computed.wrap);
        assert_eq!(back.entries.iter().map(|e| e.overridden).collect::<Vec<_>>(), vec![true, false]);
    }

    /// The fields of the table below are the layout fields `align_self` and `wrap` (ADR 0064): a change of either lays
    /// the boxes out again. They are not inherited.
    #[test]
    fn self_and_wrap_are_layout_fields_that_are_not_inherited() {
        let mut aligned = NONE;
        aligned.align_self = Some(Align::End);
        assert!(!NONE.layout_eq(&aligned));
        let mut wrapping = NONE;
        wrapping.wrap = true;
        assert!(!NONE.layout_eq(&wrapping));
        let parent = fold0(NONE, &[unit("flex_wrap"), unit("self_end")]);
        let child = fold(NONE, &[], parent.inherit, State::default(), 0);
        assert!(!child.computed.wrap && child.computed.align_self.is_none());
    }

    /// `self_*` and `flex_wrap` write their own bits, so a later one overrides an earlier one only for the same bit.
    #[test]
    fn writes_names_the_bits_of_the_new_utilities() {
        assert_eq!(writes("self_center"), writes("self_auto"));
        assert_ne!(writes("self_center"), writes("items_center"));
        assert_eq!(writes("flex_wrap"), writes("flex_nowrap"));
        assert_ne!(writes("flex_wrap"), writes("gap"));
    }

    /// Every animatable field of the motion module is named by at least one utility of the table, so a driver on a
    /// utility can reach it (#127). The shadow is the one exception: no driver names it (ADR 0070).
    #[test]
    fn every_animatable_field_is_named_by_a_utility() {
        // The modifiers (`hover`, `pressed`, ...) are lists, not utilities: `writes` has no bits for them.
        let named: std::collections::HashSet<&str> = UTILITIES
            .iter()
            .filter(|s| !matches!(s.payload, Payload::Styles))
            .flat_map(|s| field_names(s.written))
            .collect();
        for field in crate::motion::Field::ALL {
            if field == crate::motion::Field::Shadow {
                continue;
            }
            assert!(named.contains(field.name()), "no utility of the table names the field `{}`", field.name());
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
