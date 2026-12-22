//! The transitions of a shell (ADR 0067). A node whose colours change animates from the colour it shows to the new one, on
//! the frame clock of its surface. `Motion` keeps, per surface and per node identity (#112), the last target of each animated colour
//! and the transition running on it. `Motion::step` runs after `layout` and before `paint`: it writes the shown colours
//! into the computed values and the running transitions into the node's `animations` (the scene's `animations`).
//!
//! Colours are interpolated in OKLab, premultiplied by alpha (Björn Ottosson's matrices, sRGB transfer functions).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use kachel_ir::Ty;

use crate::paint::{self, PaintItem};
use crate::style::node_has_modifier;
use crate::style::{self, Computed, Easing, ModifierKind, ShadowLayer, ShadowSpec, State, Transition, UTILITIES};
use crate::{Kind, Node, Owned};

/// The interval between the frames of an animation in a headless run, in ms of fake time (ADR 0067).
pub const FRAME_MS: i64 = 16;

/// An animated field of a node (ADR 0068): a colour, the opacity, or a length in logical pixels. The names are those of
/// `computed_json`, with the sides suffixed. Transitions run on the groups of `group_of`; the springs and tweens of the drivers run on
/// any field (`Field::get` and `Field::set` read and write the field of the computed values).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    Background,
    Color,
    BorderColor,
    Opacity,
    PaddingTop,
    PaddingRight,
    PaddingBottom,
    PaddingLeft,
    MarginTop,
    MarginRight,
    MarginBottom,
    MarginLeft,
    Gap,
    Width,
    Height,
    MinWidth,
    MinHeight,
    MaxWidth,
    MaxHeight,
    BorderTop,
    BorderRight,
    BorderBottom,
    BorderLeft,
    Radius,
    TextSize,
    TranslateX,
    TranslateY,
    Scale,
    /// The box shadow: its layers, on the shadow group (ADR 0070). A transition only: a driver cannot name it.
    Shadow,
    /// The stops of a linear gradient (ADR 0070): colours, so they run on the colour group. The middle stop is
    /// set only when the gradient has one.
    GradientFrom,
    GradientVia,
    GradientTo,
}

impl Field {
    /// Every field, the colours first (the order of the animations of a node).
    pub const ALL: [Field; 32] = [
        Field::Background,
        Field::Color,
        Field::BorderColor,
        Field::Opacity,
        Field::PaddingTop,
        Field::PaddingRight,
        Field::PaddingBottom,
        Field::PaddingLeft,
        Field::MarginTop,
        Field::MarginRight,
        Field::MarginBottom,
        Field::MarginLeft,
        Field::Gap,
        Field::Width,
        Field::Height,
        Field::MinWidth,
        Field::MinHeight,
        Field::MaxWidth,
        Field::MaxHeight,
        Field::BorderTop,
        Field::BorderRight,
        Field::BorderBottom,
        Field::BorderLeft,
        Field::Radius,
        Field::TextSize,
        Field::TranslateX,
        Field::TranslateY,
        Field::Scale,
        Field::Shadow,
        Field::GradientFrom,
        Field::GradientVia,
        Field::GradientTo,
    ];

    /// The name of the field in the scene.
    pub fn name(self) -> &'static str {
        match self {
            Field::Background => "background",
            Field::Color => "color",
            Field::BorderColor => "border_color",
            Field::Opacity => "opacity",
            Field::PaddingTop => "padding_top",
            Field::PaddingRight => "padding_right",
            Field::PaddingBottom => "padding_bottom",
            Field::PaddingLeft => "padding_left",
            Field::MarginTop => "margin_top",
            Field::MarginRight => "margin_right",
            Field::MarginBottom => "margin_bottom",
            Field::MarginLeft => "margin_left",
            Field::Gap => "gap",
            Field::Width => "width",
            Field::Height => "height",
            Field::MinWidth => "min_width",
            Field::MinHeight => "min_height",
            Field::MaxWidth => "max_width",
            Field::MaxHeight => "max_height",
            Field::BorderTop => "border_top",
            Field::BorderRight => "border_right",
            Field::BorderBottom => "border_bottom",
            Field::BorderLeft => "border_left",
            Field::Radius => "radius",
            Field::TextSize => "text_size",
            Field::TranslateX => "translate_x",
            Field::TranslateY => "translate_y",
            Field::Scale => "scale",
            Field::Shadow => "shadow",
            Field::GradientFrom => "gradient_from",
            Field::GradientVia => "gradient_via",
            Field::GradientTo => "gradient_to",
        }
    }

    /// Whether the field is a colour (its values are RGBA, and transitions run on it).
    pub fn is_color(self) -> bool {
        matches!(
            self,
            Field::Background
                | Field::Color
                | Field::BorderColor
                | Field::GradientFrom
                | Field::GradientVia
                | Field::GradientTo
        )
    }

    /// The value the field has in `c`. `None` for an optional length that is not set: such a field is never animated.
    /// The border colour is the text colour when it is not set (`currentColor`).
    fn get(self, c: &Computed) -> Option<Value> {
        Some(match self {
            Field::Background => Value::Color(c.background),
            Field::Color => Value::Color(c.color),
            Field::BorderColor => Value::Color(c.border_color.unwrap_or(c.color)),
            Field::Opacity => Value::Length(c.opacity),
            Field::PaddingTop => Value::Length(c.padding[0]),
            Field::PaddingRight => Value::Length(c.padding[1]),
            Field::PaddingBottom => Value::Length(c.padding[2]),
            Field::PaddingLeft => Value::Length(c.padding[3]),
            Field::MarginTop => Value::Length(c.margin[0]),
            Field::MarginRight => Value::Length(c.margin[1]),
            Field::MarginBottom => Value::Length(c.margin[2]),
            Field::MarginLeft => Value::Length(c.margin[3]),
            Field::Gap => Value::Length(c.gap),
            Field::Width => return c.width.map(Value::Length),
            Field::Height => return c.height.map(Value::Length),
            Field::MinWidth => return c.min_width.map(Value::Length),
            Field::MinHeight => return c.min_height.map(Value::Length),
            Field::MaxWidth => return c.max_width.map(Value::Length),
            Field::MaxHeight => return c.max_height.map(Value::Length),
            Field::BorderTop => Value::Length(c.border[0]),
            Field::BorderRight => Value::Length(c.border[1]),
            Field::BorderBottom => Value::Length(c.border[2]),
            Field::BorderLeft => Value::Length(c.border[3]),
            Field::Radius => Value::Length(c.radius),
            Field::TextSize => Value::Length(c.text_size),
            Field::TranslateX => Value::Length(c.translate[0]),
            Field::TranslateY => Value::Length(c.translate[1]),
            Field::Scale => Value::Length(c.scale),
            Field::Shadow => Value::Shadow(c.shadow),
            Field::GradientFrom => return c.gradient.map(|g| Value::Color(g.from)),
            Field::GradientVia => return c.gradient.and_then(|g| g.via).map(Value::Color),
            Field::GradientTo => return c.gradient.map(|g| Value::Color(g.to)),
        })
    }

    /// Writes `value` into the field of `c`. The value has the kind of the field (a colour for a colour, else a length).
    fn set(self, c: &mut Computed, value: Value) {
        match (self, value) {
            (Field::Background, Value::Color(x)) => c.background = x,
            (Field::Color, Value::Color(x)) => c.color = x,
            (Field::BorderColor, Value::Color(x)) => c.border_color = Some(x),
            (Field::Opacity, Value::Length(x)) => c.opacity = x,
            (Field::PaddingTop, Value::Length(x)) => c.padding[0] = x,
            (Field::PaddingRight, Value::Length(x)) => c.padding[1] = x,
            (Field::PaddingBottom, Value::Length(x)) => c.padding[2] = x,
            (Field::PaddingLeft, Value::Length(x)) => c.padding[3] = x,
            (Field::MarginTop, Value::Length(x)) => c.margin[0] = x,
            (Field::MarginRight, Value::Length(x)) => c.margin[1] = x,
            (Field::MarginBottom, Value::Length(x)) => c.margin[2] = x,
            (Field::MarginLeft, Value::Length(x)) => c.margin[3] = x,
            (Field::Gap, Value::Length(x)) => c.gap = x,
            (Field::Width, Value::Length(x)) => c.width = Some(x),
            (Field::Height, Value::Length(x)) => c.height = Some(x),
            (Field::MinWidth, Value::Length(x)) => c.min_width = Some(x),
            (Field::MinHeight, Value::Length(x)) => c.min_height = Some(x),
            (Field::MaxWidth, Value::Length(x)) => c.max_width = Some(x),
            (Field::MaxHeight, Value::Length(x)) => c.max_height = Some(x),
            (Field::BorderTop, Value::Length(x)) => c.border[0] = x,
            (Field::BorderRight, Value::Length(x)) => c.border[1] = x,
            (Field::BorderBottom, Value::Length(x)) => c.border[2] = x,
            (Field::BorderLeft, Value::Length(x)) => c.border[3] = x,
            (Field::Radius, Value::Length(x)) => c.radius = x,
            (Field::TextSize, Value::Length(x)) => c.text_size = x,
            (Field::TranslateX, Value::Length(x)) => c.translate[0] = x,
            (Field::TranslateY, Value::Length(x)) => c.translate[1] = x,
            (Field::Scale, Value::Length(x)) => c.scale = x,
            (Field::Shadow, Value::Shadow(x)) => c.shadow = x,
            (Field::GradientFrom, Value::Color(x)) => {
                if let Some(g) = c.gradient.as_mut() {
                    g.from = x;
                }
            }
            (Field::GradientVia, Value::Color(x)) => {
                if let Some(g) = c.gradient.as_mut() {
                    g.via = Some(x);
                }
            }
            (Field::GradientTo, Value::Color(x)) => {
                if let Some(g) = c.gradient.as_mut() {
                    g.to = x;
                }
            }
            _ => unreachable!("`{}` is set with a value of its own kind", self.name()),
        }
    }
}

/// The value of an animated field: a colour, or a length (logical pixels; the opacity is a plain number from 0 to 1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    Color([u8; 4]),
    Length(f32),
    /// The layers of a box shadow; `None` is no shadow (ADR 0070).
    Shadow(Option<ShadowSpec>),
}

impl Value {
    /// The value as the scene shows it: `#rrggbbaa` for a colour, `12.5px` for a length, `0.5` for the opacity and `1` for
    /// the scale (plain numbers).
    pub fn text(self, field: Option<Field>) -> String {
        match self {
            Value::Color(color) => crate::style::hex(color),
            Value::Length(x) if matches!(field, Some(Field::Opacity | Field::Scale)) => x.to_string(),
            Value::Length(x) => format!("{x}px"),
            Value::Shadow(None) => "none".to_string(),
            Value::Shadow(Some(shadow)) => shadow
                .list()
                .iter()
                .map(|layer| {
                    format!(
                        "{}px {}px {}px {}px {}",
                        layer.x,
                        layer.y,
                        layer.blur,
                        layer.spread,
                        crate::style::hex(layer.color)
                    )
                })
                .collect::<Vec<_>>()
                .join(", "),
        }
    }
}

/// A colour or length of a node that a transition or a driver runs on, as the scene shows it: the field, the values it goes
/// between, how far it is (a fraction of its duration) and its kind.
#[derive(Debug, Clone, PartialEq)]
pub struct Animation {
    /// The field the run is on; `None` for an argument of a paint (M6-07c), whose property is `paint[K].ARG`.
    pub field: Option<Field>,
    pub property: Cow<'static, str>,
    pub from: Value,
    pub to: Value,
    pub progress: f64,
    pub kind: &'static str,
}

/// The groups in the bit set of a transition (ADR 0067, the M5 amendment of #111): the colours (`transition_colors`),
/// the opacity, the transform (translate and scale) and the layout (every length).
const GROUP_COLORS: u32 = 1;
const GROUP_OPACITY: u32 = 2;
const GROUP_TRANSFORM: u32 = 8;
const GROUP_LAYOUT: u32 = 16;
const GROUP_SHADOW: u32 = 4;

/// The group a field belongs to, for a transition (`transition_all` covers every group). A field with no group does not
/// transition.
fn group_of(field: Field) -> u32 {
    match field {
        Field::Background
        | Field::Color
        | Field::BorderColor
        | Field::GradientFrom
        | Field::GradientVia
        | Field::GradientTo => GROUP_COLORS,
        Field::Opacity => GROUP_OPACITY,
        Field::TranslateX | Field::TranslateY | Field::Scale => GROUP_TRANSFORM,
        Field::Shadow => GROUP_SHADOW,
        _ => GROUP_LAYOUT,
    }
}

fn srgb_to_linear(c: u8) -> f64 {
    let c = f64::from(c) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(c: f64) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let v = if c <= 0.003_130_8 { 12.92 * c } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (v * 255.0).round().clamp(0.0, 255.0) as u8
}

/// The OKLab coordinates `[L, a, b]` of an sRGB colour.
fn to_oklab(rgb: [u8; 3]) -> [f64; 3] {
    let [r, g, b] = rgb.map(srgb_to_linear);
    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    [
        0.210_454_255_3 * l + 0.793_617_785_0 * m - 0.004_072_046_8 * s,
        1.977_998_495_1 * l - 2.428_592_205_0 * m + 0.450_593_709_9 * s,
        0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766_0 * s,
    ]
}

/// The sRGB colour of OKLab coordinates, clamped to the gamut.
fn from_oklab(lab: [f64; 3]) -> [u8; 3] {
    let [lightness, a, b] = lab;
    let l = (lightness + 0.396_337_777_4 * a + 0.215_803_757_3 * b).powi(3);
    let m = (lightness - 0.105_561_345_8 * a - 0.063_854_172_8 * b).powi(3);
    let s = (lightness - 0.089_484_177_5 * a - 1.291_485_548_0 * b).powi(3);
    [
        linear_to_srgb(4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s),
        linear_to_srgb(-1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s),
        linear_to_srgb(-0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701_0 * s),
    ]
}

/// The colour between `from` and `to` at `t` (0 is `from`, 1 is `to`): OKLab, interpolated premultiplied by alpha, so a
/// transparent colour keeps the hue of the other one. A fully transparent result is transparent black.
pub fn mix(from: [u8; 4], to: [u8; 4], t: f64) -> [u8; 4] {
    let (p0, p1) = (premultiplied(from), premultiplied(to));
    let p: [f64; 4] = std::array::from_fn(|i| p0[i] + (p1[i] - p0[i]) * t);
    unpremultiplied(p)
}

/// The premultiplied OKLab coordinates `[L·α, a·α, b·α, α]` of a colour: the four channels a spring moves (ADR 0068).
fn premultiplied(c: [u8; 4]) -> [f64; 4] {
    let [l, a, b] = to_oklab([c[0], c[1], c[2]]);
    let alpha = f64::from(c[3]) / 255.0;
    [l * alpha, a * alpha, b * alpha, alpha]
}

/// The colour of premultiplied OKLab coordinates: transparent black when the alpha is not positive.
fn unpremultiplied(p: [f64; 4]) -> [u8; 4] {
    let alpha = p[3];
    if alpha <= 0.0 {
        return [0; 4];
    }
    let [r, g, b] = from_oklab([p[0] / alpha, p[1] / alpha, p[2] / alpha]);
    [r, g, b, (alpha * 255.0).round().clamp(0.0, 255.0) as u8]
}

/// The progress of an easing curve at the time fraction `t`: a cubic bezier from (0, 0) to (1, 1) with the control points of
/// the curve, found by Newton's method on x(u) = t with a bisection fallback. The linear curve is `t` itself.
pub fn ease(easing: Easing, t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    let Some([x1, y1, x2, y2]) = easing.bezier() else {
        return t;
    };
    let (x1, y1, x2, y2) = (f64::from(x1), f64::from(y1), f64::from(x2), f64::from(y2));
    let bezier =
        |u: f64, p1: f64, p2: f64| 3.0 * (1.0 - u) * (1.0 - u) * u * p1 + 3.0 * (1.0 - u) * u * u * p2 + u * u * u;
    let slope = |u: f64| 3.0 * (1.0 - u) * (1.0 - u) * x1 + 6.0 * (1.0 - u) * u * (x2 - x1) + 3.0 * u * u * (1.0 - x2);
    let mut u = t;
    for _ in 0..8 {
        let d = slope(u);
        if d.abs() < 1e-12 {
            break;
        }
        let next = (u - (bezier(u, x1, x2) - t) / d).clamp(0.0, 1.0);
        let done = (next - u).abs() < 1e-12;
        u = next;
        if done {
            break;
        }
    }
    if (bezier(u, x1, x2) - t).abs() > 1e-9 {
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..60 {
            let mid = (lo + hi) / 2.0;
            if bezier(mid, x1, x2) < t {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        u = (lo + hi) / 2.0;
    }
    bezier(u, y1, y2)
}

/// The value between `from` and `to` at `t`: a colour by `mix`, a length linearly.
fn blend(from: Value, to: Value, t: f64) -> Value {
    match (from, to) {
        (Value::Color(a), Value::Color(b)) => Value::Color(mix(a, b, t)),
        (Value::Length(a), Value::Length(b)) => Value::Length(a + (b - a) * t as f32),
        (Value::Shadow(a), Value::Shadow(b)) => Value::Shadow(blend_shadow(a, b, t)),
        _ => unreachable!("a run goes between values of one kind"),
    }
}

/// The shadow between `from` and `to` at `t` (ADR 0070): the layers pair up by their index, their geometry and their
/// colour interpolated (the colour in OKLab). A layer that one side lacks is the other side's layer with a transparent
/// colour and the same geometry, as in CSS. Without layers on both sides, there is no shadow.
fn blend_shadow(from: Option<ShadowSpec>, to: Option<ShadowSpec>, t: f64) -> Option<ShadowSpec> {
    let count = from.map_or(0, |s| s.count).max(to.map_or(0, |s| s.count));
    if count == 0 {
        return None;
    }
    let layer = |shadow: Option<ShadowSpec>, i: usize| shadow.filter(|s| i < s.count).map(|s| s.layers[i]);
    let zero = ShadowLayer { x: 0.0, y: 0.0, blur: 0.0, spread: 0.0, color: [0; 4] };
    let mut layers = [zero; 2];
    for (i, out) in layers.iter_mut().enumerate().take(count) {
        let (a, b) = match (layer(from, i), layer(to, i)) {
            (Some(a), Some(b)) => (a, b),
            (Some(a), None) => (a, ShadowLayer { color: [0; 4], ..a }),
            (None, Some(b)) => (ShadowLayer { color: [0; 4], ..b }, b),
            (None, None) => unreachable!("a layer below the count is on one side"),
        };
        let lerp = |x: f32, y: f32| x + (y - x) * t as f32;
        *out = ShadowLayer {
            x: lerp(a.x, b.x),
            y: lerp(a.y, b.y),
            blur: lerp(a.blur, b.blur),
            spread: lerp(a.spread, b.spread),
            color: mix(a.color, b.color, t),
        };
    }
    Some(ShadowSpec { layers, count })
}

/// A tween along an easing curve: a transition of a colour, or a `tween` driver. It goes from `from` to `to` between
/// `start_ms` and `start_ms + duration_ms`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Tween {
    from: Value,
    to: Value,
    start_ms: i64,
    duration_ms: i64,
    easing: Easing,
}

impl Tween {
    fn end(&self) -> i64 {
        self.start_ms + self.duration_ms
    }

    fn fraction(&self, now: i64) -> f64 {
        ((now - self.start_ms) as f64 / self.duration_ms as f64).clamp(0.0, 1.0)
    }

    fn at(&self, now: i64) -> Value {
        blend(self.from, self.to, ease(self.easing, self.fraction(now)))
    }
}

/// A spring (ADR 0068): an analytic damped oscillator of mass 1 whose distance to the target is its position. A value has
/// one coordinate (a length) or four (a colour, premultiplied OKLab and alpha, ADR 0067); each coordinate is one spring
/// channel with the same parameters. The run starts from the position and velocity the value had when it was retargeted.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Spring {
    /// The target in coordinates, and the position relative to it (`x0`) and the velocity (`v0`) at the start of the run.
    goal: [f64; 4],
    x0: [f64; 4],
    v0: [f64; 4],
    start_ms: i64,
    duration_ms: i64,
    bounce: f64,
    colour: bool,
    from: Value,
    to: Value,
}

/// The coordinates of a value: the value itself for a length, the premultiplied OKLab channels for a colour.
fn coords(value: Value) -> [f64; 4] {
    match value {
        Value::Length(x) => [f64::from(x), 0.0, 0.0, 0.0],
        Value::Color(c) => premultiplied(c),
        Value::Shadow(_) => unreachable!("the shadow is a transition only, no driver runs on it"),
    }
}

/// The value of coordinates: a colour when `colour`, else a length (its first coordinate).
fn value_of(colour: bool, p: [f64; 4]) -> Value {
    if colour {
        Value::Color(unpremultiplied(p))
    } else {
        Value::Length(p[0] as f32)
    }
}

impl Spring {
    /// The angular frequency of the spring: one period is the duration.
    fn omega(&self) -> f64 {
        2.0 * std::f64::consts::PI / (self.duration_ms as f64 / 1000.0)
    }

    fn elapsed_ms(&self, now: i64) -> i64 {
        (now - self.start_ms).max(0)
    }

    /// Position and velocity of one channel after `t` seconds, relative to the target. With `zeta = 1 - bounce`:
    /// for `zeta < 1`, `x(t) = e^(-zeta·w0·t)·(x0·cos(wd·t) + ((v0 + zeta·w0·x0)/wd)·sin(wd·t))` with `wd = w0·sqrt(1 - zeta²)`;
    /// for `zeta = 1`, `x(t) = (x0 + (v0 + w0·x0)·t)·e^(-w0·t)`. The velocity is the derivative of that.
    fn channel(&self, x0: f64, v0: f64, t: f64) -> (f64, f64) {
        let w0 = self.omega();
        let zeta = 1.0 - self.bounce;
        if zeta < 1.0 {
            let wd = w0 * (1.0 - zeta * zeta).sqrt();
            let a = zeta * w0;
            let b = (v0 + a * x0) / wd;
            let e = (-a * t).exp();
            let (c, s) = ((wd * t).cos(), (wd * t).sin());
            let x = e * (x0 * c + b * s);
            let v = e * ((b * wd - a * x0) * c - (x0 * wd + a * b) * s);
            (x, v)
        } else {
            let e = (-w0 * t).exp();
            let x = (x0 + (v0 + w0 * x0) * t) * e;
            let v = e * (v0 - w0 * (v0 + w0 * x0) * t);
            (x, v)
        }
    }

    /// The coordinates and the velocity of the spring at `now`.
    fn at(&self, now: i64) -> ([f64; 4], [f64; 4]) {
        let t = self.elapsed_ms(now) as f64 / 1000.0;
        let mut position = [0.0; 4];
        let mut velocity = [0.0; 4];
        for i in 0..4 {
            let (x, v) = self.channel(self.x0[i], self.v0[i], t);
            position[i] = self.goal[i] + x;
            velocity[i] = v;
        }
        (position, velocity)
    }

    fn shown(&self, now: i64) -> Value {
        value_of(self.colour, self.at(now).0)
    }

    /// Settled (ADR 0068): every channel is within 0.01 px (0.0005 for an OKLab or alpha channel) of the target and slower
    /// than 0.1 px/s (0.005 per second), or 10 durations have passed. Then the target is shown and the run ends.
    fn settled(&self, now: i64) -> bool {
        if self.elapsed_ms(now) as f64 >= 10.0 * self.duration_ms as f64 {
            return true;
        }
        let (position_eps, speed_eps) = if self.colour { (0.0005, 0.005) } else { (0.01, 0.1) };
        let t = self.elapsed_ms(now) as f64 / 1000.0;
        (0..4).all(|i| {
            let (x, v) = self.channel(self.x0[i], self.v0[i], t);
            x.abs() < position_eps && v.abs() < speed_eps
        })
    }
}

/// The run of the paint stack of a node as the scene shows it (M6-07): its mode (`glide` or `fade`), how far it is and the
/// kind of its driver (`tween` or `spring`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PaintRun {
    pub(crate) mode: &'static str,
    pub(crate) progress: f64,
    pub(crate) kind: &'static str,
}

/// How a paint stack changes to its new target (M6-07): a glide goes layer by layer from the values shown, a fade shows the
/// layers shown at the change with their alphas fading out while the target's layers fade in.
#[derive(Debug, Clone, PartialEq)]
enum StackMode {
    Glide { from: Vec<PaintItem>, to: Vec<PaintItem> },
    Fade { from: Vec<(PaintItem, f32)>, to: Vec<PaintItem> },
}

/// The clock of a stack run: a tween along an easing curve, or a 1-D spring from 1 to 0 (its progress is `1 - x`).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Clock {
    Tween(Tween),
    Spring(Spring),
}

impl Clock {
    /// The progress at `now`: the eased fraction of a tween, or `1 - x` of a spring. It is 0 until the delay has passed.
    fn progress(&self, now: i64) -> f64 {
        match self {
            Clock::Tween(t) => ease(t.easing, t.fraction(now)),
            Clock::Spring(s) => 1.0 - s.at(now).0[0],
        }
    }

    /// The progress the scene lists, as for every other animation (`Run::progress`): the linear fraction of the duration, rounded
    /// to 3 decimals (a spring's is capped at 1).
    fn scene_progress(&self, now: i64) -> f64 {
        let fraction = match self {
            Clock::Tween(t) => t.fraction(now),
            Clock::Spring(s) => (s.elapsed_ms(now) as f64 / s.duration_ms as f64).min(1.0),
        };
        (fraction * 1000.0).round() / 1000.0
    }

    fn done(&self, now: i64) -> bool {
        match self {
            Clock::Tween(t) => now >= t.end(),
            Clock::Spring(s) => s.settled(now),
        }
    }

    fn kind(&self) -> &'static str {
        match self {
            Clock::Tween(_) => "tween",
            Clock::Spring(_) => "spring",
        }
    }
}

/// A run of the paint stack of a node (M6-07, M6-07c): its mode, the clock of the stack's driver (none when only arguments
/// glide), and the clock of each argument of a layer that glides under its own driver (`args`, layer, name, clock).
#[derive(Debug, Clone, PartialEq)]
struct StackRun {
    mode: StackMode,
    clock: Option<Clock>,
    args: Vec<(usize, Rc<str>, Clock)>,
}

/// The driver of an argument of a paint layer (M6-07c): the layer, the argument's name and its driver.
type ArgDriver = (usize, Rc<str>, Driver);

impl StackRun {
    /// The layers shown at `now`, each with its alpha. A glide shows the interpolated stack at full alpha; a fade shows the
    /// `from` layers at `a * (1 - p)` and the `to` layers at `p`, with `p` clamped to 0..=1. Layers of alpha 0 are left out.
    fn shown(&self, now: i64) -> Vec<(PaintItem, f32)> {
        match &self.mode {
            StackMode::Glide { from, to } => from
                .iter()
                .zip(to)
                .enumerate()
                .map(|(layer, (f, t))| (self.glide_layer(layer, f, t, now), 1.0))
                .collect(),
            StackMode::Fade { from, to } => {
                let q = self.clock.map_or(1.0, |clock| clock.progress(now)).clamp(0.0, 1.0) as f32;
                from.iter()
                    .map(|(item, alpha)| (item.clone(), alpha * (1.0 - q)))
                    .chain(to.iter().map(|item| (item.clone(), q)))
                    .filter(|(_, alpha)| *alpha > 0.0)
                    .collect()
            }
        }
    }

    /// The clock of an argument `arg` of `layer`: its own, else the stack's. None when no clock runs for it.
    fn arg_clock(&self, layer: usize, arg: &str) -> Option<Clock> {
        let own = self.args.iter().find(|(l, a, _)| *l == layer && &**a == arg).map(|(_, _, clock)| *clock);
        own.or(self.clock)
    }

    /// One layer of a glide at `now` (M6-07c): a fill's color and a border's width and color each have their own progress;
    /// the other layers have the stack's. The two sides have the same kind (`paint::same_shape`).
    fn glide_layer(&self, layer: usize, from: &PaintItem, to: &PaintItem, now: i64) -> PaintItem {
        let one = |arg: &str| {
            let p = self.arg_clock(layer, arg).map_or(1.0, |clock| clock.progress(now));
            paint::glide(std::slice::from_ref(from), std::slice::from_ref(to), p).remove(0)
        };
        match from {
            PaintItem::Fill(_) => one("color"),
            PaintItem::Border { .. } => {
                let (PaintItem::Border { widths, .. }, PaintItem::Border { color, .. }) = (one("width"), one("color"))
                else {
                    unreachable!("a border glides to a border");
                };
                PaintItem::Border { widths, color }
            }
            _ => one(""),
        }
    }

    /// The clock the scene shows: the stack's, else the first argument's (a run has one of them).
    fn scene_clock(&self) -> Clock {
        self.clock.or_else(|| self.args.first().map(|(_, _, clock)| *clock)).expect("a run has a clock")
    }

    /// Whether every clock of the run has ended.
    fn done(&self, now: i64) -> bool {
        self.clock.map_or(true, |clock| clock.done(now)) && self.args.iter().all(|(_, _, clock)| clock.done(now))
    }

    fn mode_name(&self) -> &'static str {
        match self.mode {
            StackMode::Glide { .. } => "glide",
            StackMode::Fade { .. } => "fade",
        }
    }

    /// The animations of the arguments that glide (M6-07c): `paint[K].color` or `paint[K].width` of each layer whose value
    /// changes and whose clock runs (its own driver, else the stack's), from the value the layer has at the start of the
    /// glide to its target, with the progress and the kind of that clock.
    fn arg_animations(&self, now: i64) -> Vec<Animation> {
        let StackMode::Glide { from, to } = &self.mode else { return Vec::new() };
        let mut out = Vec::new();
        for (layer, (f, t)) in from.iter().zip(to).enumerate() {
            for arg in gliding_args(f) {
                let Some((from_value, to_value)) = arg_values(f, t, arg) else { continue };
                if from_value == to_value {
                    continue;
                }
                let Some(clock) = self.arg_clock(layer, arg) else { continue };
                out.push(Animation {
                    field: None,
                    property: Cow::Owned(format!("paint[{layer}].{arg}")),
                    from: from_value,
                    to: to_value,
                    progress: clock.scene_progress(now),
                    kind: clock.kind(),
                });
            }
        }
        out
    }

    /// The run with the drivers it has now (`stack_frame`): a fade needs the stack's driver, a glide keeps the stack's clock
    /// only while there is one, and keeps the arguments whose drivers are still there. None when no clock is left.
    fn kept(mut self, driver: Option<Driver>, args: &[ArgDriver]) -> Option<StackRun> {
        if driver.is_none() {
            if matches!(self.mode, StackMode::Fade { .. }) {
                return None;
            }
            self.clock = None;
        }
        self.args.retain(|(layer, arg, _)| args.iter().any(|(l, a, _)| l == layer && a == arg));
        (self.clock.is_some() || !self.args.is_empty()).then_some(self)
    }
}

/// The arguments of a layer that glide (M6-07c, `elements::PAINT_ARGS`): a fill's color, a border's width and color.
fn gliding_args(item: &PaintItem) -> &'static [&'static str] {
    match item {
        PaintItem::Fill(_) => &["color"],
        PaintItem::Border { .. } => &["width", "color"],
        PaintItem::Gradient { .. } | PaintItem::Shadow { .. } => &[],
    }
}

/// The values of an argument of a layer that glides, from `from` to `to`: a fill's color, a border's color, or a border's
/// width (the largest of its four sides). None for another argument.
fn arg_values(from: &PaintItem, to: &PaintItem, arg: &str) -> Option<(Value, Value)> {
    let widest = |widths: &[f32; 4]| widths.iter().copied().fold(0.0, f32::max);
    match (from, to, arg) {
        (PaintItem::Fill(c), PaintItem::Fill(d), "color") => Some((Value::Color(*c), Value::Color(*d))),
        (PaintItem::Border { color: c, .. }, PaintItem::Border { color: d, .. }, "color") => {
            Some((Value::Color(*c), Value::Color(*d)))
        }
        (PaintItem::Border { widths: w, .. }, PaintItem::Border { widths: v, .. }, "width") => {
            Some((Value::Length(widest(w)), Value::Length(widest(v))))
        }
        _ => None,
    }
}

/// The paint stack of a node between frames (M6-07): its last target, and the run towards it, if one runs.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StackProp {
    target: Vec<PaintItem>,
    run: Option<StackRun>,
    /// The run was started by a `starting` or `exiting` block, or by a return (M6-08); it goes on without a driver.
    lifecycle: bool,
    /// The run is a ghost's: the stack of an `exiting` block (M6-08).
    exit: bool,
}

/// The stack of a node at `now` (M6-07). The first sight takes the target. A changed target starts a run under the drivers
/// (`start_stack`); a run that is done is dropped; without a driver the stack jumps. A lifecycle run goes on while its target
/// holds, whatever the driver (M6-08).
fn stack_frame(
    prev: Option<&StackProp>,
    target: Vec<PaintItem>,
    driver: Option<Driver>,
    args: &[ArgDriver],
    now: i64,
    reduced: bool,
) -> StackProp {
    let Some(prev) = prev else {
        return StackProp { target, run: None, lifecycle: false, exit: false };
    };
    let (run, lifecycle) = if prev.target != target {
        (start_stack(prev, &target, driver, args, now, reduced), false)
    } else if prev.lifecycle {
        (prev.run.clone(), true)
    } else {
        (prev.run.clone().and_then(|run| run.kept(driver, args)), false)
    };
    let run = run.filter(|run| !run.done(now));
    StackProp { target, run, lifecycle, exit: false }
}

/// The stack of a node at `now` (M6-07, M6-08). A node seen for the first time whose `starting` block has a `paint` entry runs
/// from the `starting` stack to its own; a node that returns from its ghost (`exit`) runs from what the ghost shows to its own
/// stack under the `starting` driver. Otherwise `stack_frame`.
fn node_stack(
    prev: Option<&StackProp>,
    node: &Node,
    target: Vec<PaintItem>,
    args: &[ArgDriver],
    now: i64,
    reduced: bool,
) -> StackProp {
    let lifecycle = |from: &StackProp, kind: ModifierKind| {
        let driver = Some(lifecycle_paint_driver(node, kind));
        let run = start_stack(from, &target, driver, args, now, reduced).filter(|run| !run.done(now));
        StackProp { target: target.clone(), run, lifecycle: true, exit: false }
    };
    match prev {
        None if block_has_paint(node, "starting") => {
            let starting = block_paint(
                &node.props,
                State { hovered: node.hovered, pressed: node.pressed, starting: true, exiting: false },
            );
            let from = StackProp { target: starting, run: None, lifecycle: false, exit: false };
            lifecycle(&from, ModifierKind::Starting)
        }
        Some(prev) if prev.exit && prev.target != target => lifecycle(prev, ModifierKind::Starting),
        _ => stack_frame(prev, target, paint_driver(node), args, now, reduced),
    }
}

/// Whether the block `label` (`starting` or `exiting`) of a node has a `paint` entry (M6-08).
fn block_has_paint(node: &Node, label: &str) -> bool {
    node.props.iter().any(|(l, block)| {
        &**l == label
            && match block.info().ty() {
                Ty::Record(fields, _) => fields.iter().any(|(name, _)| name == "paint"),
                _ => false,
            }
    })
}

/// The paint stack of the props `props` in `state` (M6-08): `effective_props` with the blocks that the state holds.
fn block_paint(props: &[(Rc<str>, Owned)], state: State) -> Vec<PaintItem> {
    paint::of_props(&style::effective_props(props, state))
}

/// The driver of the paint stack of a lifecycle block `kind` (M6-08, ADR 0077): the block's own `paint` motion, else the
/// node's `paint` driver, else `LIFECYCLE_DEFAULT`.
fn lifecycle_paint_driver(node: &Node, kind: ModifierKind) -> Driver {
    drivers(&node.props)
        .iter()
        .find_map(|(site, driver)| match site {
            Site::Modifier(k, name) if *k == kind && &**name == "paint" => Some(*driver),
            _ => None,
        })
        .or_else(|| paint_driver(node))
        .unwrap_or(LIFECYCLE_DEFAULT)
}

/// The clock of a driver from `now` (M6-07): a spring (a tween of 0 to 1 under Reduce Motion, with an `ease`), or a tween.
/// None for a zero duration.
fn clock_of(drive: Driver, now: i64, reduced: bool) -> Option<Clock> {
    let (duration_ms, delay_ms) = match drive {
        Driver::Spring { duration_ms, delay_ms, .. } | Driver::Tween { duration_ms, delay_ms, .. } => {
            (duration_ms, delay_ms)
        }
    };
    if duration_ms <= 0 {
        return None;
    }
    Some(match drive {
        Driver::Spring { bounce, .. } if !reduced => Clock::Spring(Spring {
            goal: [0.0; 4],
            x0: [1.0, 0.0, 0.0, 0.0],
            v0: [0.0; 4],
            start_ms: now + delay_ms,
            duration_ms,
            bounce,
            colour: false,
            from: Value::Length(1.0),
            to: Value::Length(0.0),
        }),
        Driver::Tween { easing, .. } => Clock::Tween(Tween {
            from: Value::Length(0.0),
            to: Value::Length(1.0),
            start_ms: now + delay_ms,
            duration_ms,
            easing,
        }),
        Driver::Spring { .. } => Clock::Tween(Tween {
            from: Value::Length(0.0),
            to: Value::Length(1.0),
            start_ms: now + delay_ms,
            duration_ms,
            easing: Easing::Default,
        }),
    })
}

/// The run that a changed target starts (M6-07), from what is shown at `now`. The shown stack glides when it is one plain
/// stack (no fade running) of the same shape as the target, and it is not Reduce Motion (#124); a glide runs under the
/// stack's driver and the drivers of its arguments, and needs one of them. Otherwise the shown layers cross-fade under the
/// stack's driver (the arguments' drivers do not apply), and without a stack driver the change jumps.
fn start_stack(
    prev: &StackProp,
    target: &[PaintItem],
    driver: Option<Driver>,
    args: &[ArgDriver],
    now: i64,
    reduced: bool,
) -> Option<StackRun> {
    let stack_clock = driver.and_then(|drive| clock_of(drive, now, reduced));
    let shown: Vec<(PaintItem, f32)> = match &prev.run {
        Some(run) => run.shown(now),
        None => prev.target.iter().map(|item| (item.clone(), 1.0)).collect(),
    };
    let plain = prev.run.as_ref().map_or(true, |run| matches!(run.mode, StackMode::Glide { .. }));
    let items: Vec<PaintItem> = shown.iter().map(|(item, _)| item.clone()).collect();
    if !reduced && plain && paint::same_shape(&items, target) {
        let arg_clocks: Vec<(usize, Rc<str>, Clock)> = args
            .iter()
            .filter_map(|(layer, arg, drive)| Some((*layer, Rc::clone(arg), clock_of(*drive, now, reduced)?)))
            .collect();
        if stack_clock.is_none() && arg_clocks.is_empty() {
            return None;
        }
        return Some(StackRun {
            mode: StackMode::Glide { from: items, to: target.to_vec() },
            clock: stack_clock,
            args: arg_clocks,
        });
    }
    let clock = stack_clock?;
    Some(StackRun {
        mode: StackMode::Fade {
            from: shown.into_iter().filter(|(_, alpha)| *alpha > 0.0).collect(),
            to: target.to_vec(),
        },
        clock: Some(clock),
        args: Vec::new(),
    })
}

/// The driver of the paint stack of a node (M6-07): the `paint` motion, overridden by the `paint` motion of a `hover` or
/// `pressed` block that holds (as `field_drivers` does for the fields).
fn paint_driver(node: &Node) -> Option<Driver> {
    let all = drivers(&node.props);
    let mut driver = all.iter().find_map(|(site, d)| match site {
        Site::Prop(name) | Site::Named(name) if &**name == "paint" => Some(*d),
        _ => None,
    });
    for (kind, holds) in [(ModifierKind::Hover, node.hovered), (ModifierKind::Pressed, node.pressed)] {
        if !holds {
            continue;
        }
        let block = all.iter().find_map(|(site, d)| match site {
            Site::Modifier(k, name) if *k == kind && &**name == "paint" => Some(*d),
            _ => None,
        });
        if block.is_some() {
            driver = block;
        }
    }
    driver
}

/// The drivers of the arguments of the paint layers of a node (M6-07c): the `paint[K].ARG` motions, where a `hover` or
/// `pressed` block's motion for an argument wins while the block holds.
fn paint_arg_drivers(node: &Node) -> Vec<ArgDriver> {
    fn put(out: &mut Vec<ArgDriver>, layer: usize, arg: &Rc<str>, driver: Driver) {
        match out.iter_mut().find(|(l, a, _)| *l == layer && a == arg) {
            Some(entry) => entry.2 = driver,
            None => out.push((layer, Rc::clone(arg), driver)),
        }
    }
    let all = drivers(&node.props);
    let mut out: Vec<ArgDriver> = Vec::new();
    for (site, driver) in &all {
        if let Site::PaintArg { layer, arg, modifier: None } = site {
            put(&mut out, *layer, arg, *driver);
        }
    }
    for (kind, holds) in [(ModifierKind::Hover, node.hovered), (ModifierKind::Pressed, node.pressed)] {
        if !holds {
            continue;
        }
        for (site, driver) in &all {
            if let Site::PaintArg { layer, arg, modifier: Some(k) } = site {
                if *k == kind {
                    put(&mut out, *layer, arg, *driver);
                }
            }
        }
    }
    out
}

/// The run of a field: a transition of a colour (`Transition`), a tween or a spring of a driver (ADR 0068). `Enter` and
/// `Exit` are the runs of the `starting` and `exiting` values of a node (#112): a transition of the node's own group.
/// `EnterSpring` and `ExitSpring` are the same runs with a spring of a lifecycle block's driver (M6-08).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Run {
    Transition(Tween),
    Tween(Tween),
    Spring(Spring),
    Enter(Tween),
    Exit(Tween),
    EnterSpring(Spring),
    ExitSpring(Spring),
}

impl Run {
    fn shown(&self, now: i64) -> Value {
        match self {
            Run::Transition(t) | Run::Tween(t) | Run::Enter(t) | Run::Exit(t) => t.at(now),
            Run::Spring(s) | Run::EnterSpring(s) | Run::ExitSpring(s) => s.shown(now),
        }
    }

    fn done(&self, now: i64) -> bool {
        match self {
            Run::Transition(t) | Run::Tween(t) | Run::Enter(t) | Run::Exit(t) => now >= t.end(),
            Run::Spring(s) | Run::EnterSpring(s) | Run::ExitSpring(s) => s.settled(now),
        }
    }

    fn start_value(&self) -> Value {
        match self {
            Run::Transition(t) | Run::Tween(t) | Run::Enter(t) | Run::Exit(t) => t.from,
            Run::Spring(s) | Run::EnterSpring(s) | Run::ExitSpring(s) => s.from,
        }
    }

    fn target_value(&self) -> Value {
        match self {
            Run::Transition(t) | Run::Tween(t) | Run::Enter(t) | Run::Exit(t) => t.to,
            Run::Spring(s) | Run::EnterSpring(s) | Run::ExitSpring(s) => s.to,
        }
    }

    /// The fraction of the run done at `now`, rounded to 3 decimals: of the duration (a spring's is capped at 1).
    fn progress(&self, now: i64) -> f64 {
        let fraction = match self {
            Run::Transition(t) | Run::Tween(t) | Run::Enter(t) | Run::Exit(t) => t.fraction(now),
            Run::Spring(s) | Run::EnterSpring(s) | Run::ExitSpring(s) => {
                (s.elapsed_ms(now) as f64 / s.duration_ms as f64).min(1.0)
            }
        };
        (fraction * 1000.0).round() / 1000.0
    }

    fn kind(&self) -> &'static str {
        match self {
            Run::Transition(_) => "transition",
            Run::Tween(_) => "tween",
            Run::Spring(_) => "spring",
            Run::Enter(_) | Run::EnterSpring(_) => "starting",
            Run::Exit(_) | Run::ExitSpring(_) => "exiting",
        }
    }

    /// Whether the run is the one `drive` asks for: a transition for no driver, a tween or a spring for its driver. A
    /// lifecycle run goes on while its target holds, whatever the driver (M6-08).
    fn driven_by(&self, drive: Option<Driver>) -> bool {
        matches!(
            (self, drive),
            (Run::Transition(_), None)
                | (Run::Enter(_) | Run::Exit(_) | Run::EnterSpring(_) | Run::ExitSpring(_), _)
                | (Run::Tween(_), Some(Driver::Tween { .. }))
                | (Run::Spring(_), Some(Driver::Spring { .. }))
        )
    }
}

/// A field of a node: its last target (the value its style asks for) and the run towards it, if one runs.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Prop {
    target: Value,
    run: Option<Run>,
}

impl Prop {
    /// The value shown at `now`: the run's, else the target.
    fn shown(&self, now: i64) -> Value {
        match self.run {
            Some(run) => run.shown(now),
            None => self.target,
        }
    }
}

/// The state of a node: its animated fields, each with its target and its run.
type NodeProps = Vec<(Field, Prop)>;

/// The transitions and drivers of one surface, and its exits (#112, ADR 0069). The node identities are those of
/// `Node::ident`. A node with an `exiting` modifier is recorded in `exits` with the frame it is in; when it is gone from
/// the next frame it becomes a ghost in `ghosts`, which `step` puts back into the tree until its glide is done.
#[derive(Debug, Default)]
pub struct Motion {
    nodes: HashMap<String, NodeProps>,
    stacks: HashMap<String, StackProp>,
    exits: HashMap<String, LastNode>,
    ghosts: Vec<Ghost>,
    running: bool,
    /// Reduce Motion (#124): the geometry jumps, and the colours and the opacity still run.
    reduced: bool,
}

/// The fade of a node that enters or leaves under Reduce Motion, in ms (#124): an `ease_out` of the opacity.
pub const REDUCED_FADE_MS: i64 = 150;

/// Whether a field still animates under Reduce Motion (#124): the colours and the opacity do, every other field jumps.
fn moves_under_reduced(field: Field) -> bool {
    field.is_color() || field == Field::Opacity
}

/// Reduce Motion from the environment (#124): `KACHEL_REDUCED_MOTION=1` is on, any other value or none is off. A shell or a
/// render reads it once when it starts, and gives it to its `Motion`s.
pub fn reduced_from_env() -> bool {
    std::env::var("KACHEL_REDUCED_MOTION").is_ok_and(|value| value == "1")
}

/// A node of a frame with an `exiting` modifier: its subtree as it was shown, its parent, the identities of its previous
/// siblings (the nearest first) and the inherited values it was folded under.
#[derive(Debug, Clone)]
struct LastNode {
    node: Node,
    parent: Rc<str>,
    previous: Vec<Rc<str>>,
    inherit: style::Inherit,
}

/// A node that left (#112): a frozen copy of its subtree, whose root runs to the `exiting` values, and where it goes back.
#[derive(Debug)]
struct Ghost {
    node: Node,
    parent: Rc<str>,
    previous: Vec<Rc<str>>,
    props: NodeProps,
    /// The paint stack of the ghost's root, from what it showed to the `exiting` stack (M6-08), if its `exiting` block has a
    /// `paint` entry.
    stack: Option<StackProp>,
}

/// The state of one frame of a surface, which `visit` reads and writes.
struct Pass<'a> {
    prev: &'a HashMap<String, NodeProps>,
    prev_stacks: &'a HashMap<String, StackProp>,
    now: i64,
    next: HashMap<String, NodeProps>,
    next_stacks: HashMap<String, StackProp>,
    exits: HashMap<String, LastNode>,
    running: bool,
    reduced: bool,
}

impl Motion {
    /// The motion of a surface. `reduced` is Reduce Motion (#124), read once when the shell starts (`reduced_from_env`).
    pub fn new(reduced: bool) -> Self {
        Motion { reduced, ..Motion::default() }
    }

    /// Whether Reduce Motion is on for this motion.
    pub fn reduced(&self) -> bool {
        self.reduced
    }

    /// Whether a run was still going after the last `step`.
    pub fn is_running(&self) -> bool {
        self.running
    }

    /// Writes the values shown at `now_ms` into the folded values of `root`, which `layout` has set, and records the runs
    /// on each node. The fields of a `starting` or `exiting` block glide with the block's `~`, else the property's own
    /// motion, else `Ease(150ms)` (M6-08). A node seen for the first time takes its values without animating, unless its style has a `starting`
    /// modifier (its glide in); a node that is not in `root` any more is forgotten, unless it has an `exiting` modifier:
    /// then it stays as a ghost (#112). Returns whether a run is still going.
    pub fn step(&mut self, root: &mut Node, now_ms: i64) -> bool {
        // A ghost whose identity is back in the tree is dropped: the node starts from the values the ghost shows (ADR 0069).
        if !self.ghosts.is_empty() {
            let mut idents = HashSet::new();
            identities(root, &mut idents);
            let (back, gone): (Vec<Ghost>, Vec<Ghost>) =
                std::mem::take(&mut self.ghosts).into_iter().partition(|ghost| idents.contains(&*ghost.node.ident));
            for ghost in back {
                // The stack of the ghost goes back with it, so that `visit` sees it leave the ghost (M6-08).
                if let Some(stack) = ghost.stack {
                    self.stacks.insert(element_root(&ghost.node).ident.to_string(), stack);
                }
                self.nodes.insert(ghost.node.ident.to_string(), ghost.props);
            }
            self.ghosts = gone;
        }
        let mut pass = Pass {
            prev: &self.nodes,
            prev_stacks: &self.stacks,
            now: now_ms,
            next: HashMap::new(),
            next_stacks: HashMap::new(),
            exits: HashMap::new(),
            running: false,
            reduced: self.reduced,
        };
        visit(&mut pass, root, None, style::Inherit::default(), true);
        let Pass { next, next_stacks, exits, mut running, .. } = pass;
        // The nodes of the last frame that are gone now, whose parent is still there, become ghosts.
        let left = std::mem::replace(&mut self.exits, exits);
        for (ident, last) in left {
            if next.contains_key(&ident) || !next.contains_key(&*last.parent) {
                continue;
            }
            let key = element_root(&last.node).ident.to_string();
            if let Some(ghost) = ghost_of(last, now_ms, self.reduced, self.stacks.get(&key)) {
                self.ghosts.push(ghost);
            }
        }
        // A ghost whose parent is gone is dropped; the others go on, and are put back into the tree.
        let mut ghosts = Vec::new();
        for mut ghost in std::mem::take(&mut self.ghosts) {
            if next.contains_key(&*ghost.parent) && advance(&mut ghost, now_ms) {
                ghosts.push(ghost);
            }
        }
        for ghost in &ghosts {
            insert_ghost(root, ghost);
        }
        // `visit` ran before the ghosts were put back: a node that leaves after them needs them among its siblings, to keep
        // its place.
        for (ident, last) in self.exits.iter_mut() {
            if ghosts.iter().any(|ghost| ghost.parent == last.parent) {
                if let Some(parent) = find_mut(root, &last.parent) {
                    let before = parent.children.iter().take_while(|child| *child.ident != **ident);
                    last.previous = before.map(|child| Rc::clone(&child.ident)).collect();
                    last.previous.reverse();
                }
            }
        }
        running |= !ghosts.is_empty();
        self.nodes = next;
        self.stacks = next_stacks;
        self.ghosts = ghosts;
        self.running = running;
        running
    }
}

/// The identities of the nodes of `node` and below.
fn identities(node: &Node, out: &mut HashSet<String>) {
    out.insert(node.ident.to_string());
    for child in &node.children {
        identities(child, out);
    }
}

/// The ghost of a node that left (#112): its subtree, frozen as it was shown, and the runs of its root from the values it
/// showed to its `exiting` values. A field that its transition covers glides; another one jumps. A node with no field to
/// glide has no ghost (it is gone at once).
fn ghost_of(last: LastNode, now: i64, reduced: bool, last_stack: Option<&StackProp>) -> Option<Ghost> {
    let state = State { hovered: false, pressed: false, starting: false, exiting: true };
    // A component has no style: the element its body builds is the one that glides out (a component's `if` branch).
    let exiting = style::of_state(element_root(&last.node), last.inherit, state)?;
    // The opacity of the node in its normal state: an `exiting` style that does not change it leaves it to the fade below.
    let normal = State { hovered: last.node.hovered, pressed: last.node.pressed, starting: false, exiting: false };
    let normal_opacity =
        style::of_state(element_root(&last.node), last.inherit, normal).and_then(|f| Field::Opacity.get(&f.computed));
    // A lifecycle block (M6-08): the `exiting` driver of every field, computed before the node is moved.
    let blocks = element_root(&last.node).props.iter().any(|(l, _)| &**l == "exiting");
    let exit_drivers: Vec<(Field, Driver)> = if blocks {
        let base = field_drivers(element_root(&last.node));
        Field::ALL
            .iter()
            .map(|&f| (f, lifecycle_driver(element_root(&last.node), ModifierKind::Exiting, f, &base)))
            .collect()
    } else {
        Vec::new()
    };
    // A lifecycle block's paint (M6-08): the stack runs from what the node showed to the `exiting` stack, under the `exiting`
    // driver. Computed before the node is moved.
    let stack = block_has_paint(element_root(&last.node), "exiting").then(|| {
        let root = element_root(&last.node);
        let target = block_paint(&root.props, State { hovered: false, pressed: false, starting: false, exiting: true });
        let from = last_stack.cloned().unwrap_or_else(|| StackProp {
            target: crate::paint_of(root).into_owned(),
            run: None,
            lifecycle: false,
            exit: false,
        });
        let driver = Some(lifecycle_paint_driver(root, ModifierKind::Exiting));
        let run =
            start_stack(&from, &target, driver, &paint_arg_drivers(root), now, reduced).filter(|run| !run.done(now));
        StackProp { target, run, lifecycle: true, exit: true }
    });
    let mut node = last.node;
    let folded = element_root_mut(&mut node).folded.as_mut()?;
    let t = folded.computed.transition;
    let mut props: NodeProps = Vec::new();
    // Reduce Motion (#124): a change of geometry is left out, and the opacity fades out instead (from its shown value to 0),
    // unless the exiting style sets the opacity itself.
    let shown_opacity = Field::Opacity.get(&folded.computed);
    let sets_opacity = normal_opacity != Field::Opacity.get(&exiting.computed);
    let geometry_changes = reduced
        && Field::ALL.into_iter().any(|field| {
            !moves_under_reduced(field)
                && matches!((field.get(&folded.computed), field.get(&exiting.computed)), (Some(from), Some(to)) if from != to)
        });
    for field in Field::ALL {
        let (Some(from), Some(to)) = (field.get(&folded.computed), field.get(&exiting.computed)) else {
            continue;
        };
        if from == to {
            continue;
        }
        // The ghost stays as it was shown: a jump to the exiting geometry would be the movement the fade replaces.
        if reduced && !moves_under_reduced(field) {
            continue;
        }
        if geometry_changes && field == Field::Opacity && !sets_opacity {
            continue;
        }
        if blocks {
            let driver = exit_drivers.iter().find(|(f, _)| *f == field).map_or(LIFECYCLE_DEFAULT, |(_, d)| *d);
            match lifecycle_run(from, to, driver, now, field, true) {
                Some(run) => props.push((field, Prop { target: to, run: Some(run) })),
                None => field.set(&mut folded.computed, to),
            }
        } else if t.groups & group_of(field) != 0 && t.duration_ms > 0 {
            let run =
                Run::Exit(Tween { from, to, start_ms: now + t.delay_ms, duration_ms: t.duration_ms, easing: t.easing });
            props.push((field, Prop { target: to, run: Some(run) }));
        } else {
            field.set(&mut folded.computed, to);
        }
    }
    if let (true, false, Some(from)) = (geometry_changes, sets_opacity, shown_opacity) {
        let run = Run::Exit(Tween {
            from,
            to: Value::Length(0.0),
            start_ms: now,
            duration_ms: REDUCED_FADE_MS,
            easing: Easing::Out,
        });
        props.push((Field::Opacity, Prop { target: Value::Length(0.0), run: Some(run) }));
    }
    if props.is_empty() && stack.is_none() {
        return None;
    }
    node.hovered = false;
    node.pressed = false;
    node.exiting = true;
    node.animations = Vec::new();
    // A ghost does not run its paint stack any more: it shows the stack it is built with (M6-07). A ghost with an `exiting`
    // paint entry shows its stack instead (M6-08, in `advance`).
    node.paint_shown = None;
    node.paint_run = None;
    Some(Ghost { node, parent: last.parent, previous: last.previous, props, stack })
}

/// The element a node paints as: the node itself, or for a component (which has no style) the element its body builds.
fn element_root(node: &Node) -> &Node {
    match (&node.kind, node.children.first()) {
        (Kind::Component { .. }, Some(child)) => element_root(child),
        _ => node,
    }
}

/// `element_root`, mutable.
fn element_root_mut(node: &mut Node) -> &mut Node {
    if matches!(node.kind, Kind::Component { .. }) && !node.children.is_empty() {
        return element_root_mut(&mut node.children[0]);
    }
    node
}

/// Moves the runs of a ghost to `now` and writes the values they show into its root (#112). Returns whether a run is left.
fn advance(ghost: &mut Ghost, now: i64) -> bool {
    let Some(folded) = element_root_mut(&mut ghost.node).folded.as_mut() else {
        return false;
    };
    for (field, prop) in ghost.props.iter_mut() {
        if prop.run.is_some_and(|run| run.done(now)) {
            prop.run = None;
        }
        field.set(&mut folded.computed, prop.shown(now));
    }
    let root = element_root_mut(&mut ghost.node);
    root.animations = ghost
        .props
        .iter()
        .filter_map(|(field, prop)| {
            prop.run.map(|run| Animation {
                field: Some(*field),
                property: Cow::Borrowed(field.name()),
                from: run.start_value(),
                to: run.target_value(),
                progress: run.progress(now),
                kind: run.kind(),
            })
        })
        .collect();
    // The paint stack of the ghost (M6-08): it shows the layers of its run, else its `exiting` stack.
    let mut stack_running = false;
    if let Some(stack) = ghost.stack.as_mut() {
        if stack.run.as_ref().is_some_and(|run| run.done(now)) {
            stack.run = None;
        }
        match &stack.run {
            Some(run) => {
                show_run(root, run, now);
                root.animations.extend(run.arg_animations(now));
                stack_running = true;
            }
            None => root.paint_shown = Some(stack.target.iter().map(|item| (item.clone(), 1.0)).collect()),
        }
    }
    stack_running || ghost.props.iter().any(|(_, prop)| prop.run.is_some())
}

/// Puts a copy of a ghost back into the tree where it was: after the nearest of its previous siblings that is still there,
/// else before all children of its parent (#112, #125). A parent that is not in the tree takes nothing.
fn insert_ghost(root: &mut Node, ghost: &Ghost) {
    let Some(parent) = find_mut(root, &ghost.parent) else {
        return;
    };
    let at = ghost
        .previous
        .iter()
        .find_map(|previous| parent.children.iter().position(|child| child.ident == *previous))
        .map_or(0, |i| i + 1);
    parent.children.insert(at, ghost.node.clone());
}

/// The node with the identity `ident` in `node` and below.
fn find_mut<'n>(node: &'n mut Node, ident: &str) -> Option<&'n mut Node> {
    if &*node.ident == ident {
        return Some(node);
    }
    node.children.iter_mut().find_map(|child| find_mut(child, ident))
}

/// The driver of each field of a node that applies now: the drivers of its props, and of the utilities of its style that a
/// site names (ADR 0068). The first driver of a field wins. A modifier block that holds wins for its fields (M6-07): while
/// the node is hovered, the `hover` drivers replace the base ones of their fields, and while it is pressed the `pressed`
/// ones replace those in turn. So entering runs the block's motion and leaving runs the base motion.
fn field_drivers(node: &Node) -> Vec<(Field, Driver)> {
    let all = drivers(&node.props);
    let mut out: Vec<(Field, Driver)> = Vec::new();
    for (site, driver) in &all {
        let fields: Vec<Field> = match site {
            Site::Prop(name) => field_named(name).into_iter().collect(),
            Site::Named(name) => prop_fields(name),
            Site::Modifier(..) | Site::PaintArg { .. } => continue,
            Site::StyleItem(k) => match crate::style::node_items(node).get(*k) {
                Some(crate::style::Item::Utility(a)) => {
                    crate::style::field_names(a.spec.written).into_iter().filter_map(field_named).collect()
                }
                _ => Vec::new(),
            },
        };
        for field in fields {
            if !out.iter().any(|(f, _)| *f == field) {
                out.push((field, *driver));
            }
        }
    }
    for (kind, holds) in [(ModifierKind::Hover, node.hovered), (ModifierKind::Pressed, node.pressed)] {
        if !holds {
            continue;
        }
        let mut block: Vec<(Field, Driver)> = Vec::new();
        for (site, driver) in &all {
            let Site::Modifier(k, name) = site else { continue };
            if *k != kind {
                continue;
            }
            for field in prop_fields(name) {
                if !block.iter().any(|(f, _)| *f == field) {
                    block.push((field, *driver));
                }
            }
        }
        for (field, driver) in block {
            out.retain(|(f, _)| *f != field);
            out.push((field, driver));
        }
    }
    out
}

/// The field of a name in the scene (`width`, `padding_top`, ...), if it is an animatable field.
fn field_named(name: &str) -> Option<Field> {
    Field::ALL.into_iter().find(|field| field.name() == name && *field != Field::Shadow)
}

/// One node of a frame and its children (see `Motion::step`): the runs of its fields are recorded in `pass`, and the node is
/// kept as an exit when it has an `exiting` modifier (#112).
///
/// A node with a `starting` or `exiting` block runs its lifecycle fields with the block's motion, else the property's own,
/// else `LIFECYCLE_DEFAULT` (M6-08).
///
/// The content of a popup or a panel is not visited with the surface that holds it: it is a surface of its own, with its own
/// motion, which knows its pointer (#125). Only its root is, so that it can leave as a ghost. `is_root` is true for the root
/// of the surface that is stepped.
fn visit(
    pass: &mut Pass<'_>,
    node: &mut Node,
    parent_color: Option<[u8; 4]>,
    parent_inherit: style::Inherit,
    is_root: bool,
) {
    let prev = pass.prev;
    let now = pass.now;
    let ident = Rc::clone(&node.ident);
    let first_sight = !prev.contains_key(&*ident);
    let previous: &[(Field, Prop)] = prev.get(&*ident).map_or(&[], Vec::as_slice);
    let drives = field_drivers(node);
    // The content of a popup or a panel that is not the root is drawn by its own surface (#128).
    let own_surface = node.kind.is_own_surface() && !is_root;
    // The values a node glides in from (#112): its style folded in the `starting` state, on its first frame only.
    let from_values: Option<Computed> = if first_sight && node_has_modifier(node, Some(ModifierKind::Starting)) {
        let state = State { hovered: node.hovered, pressed: node.pressed, starting: true, exiting: false };
        style::of_state(node, parent_inherit, state).map(|folded| folded.computed)
    } else {
        None
    };
    let mut animations = Vec::new();
    let mut props: NodeProps = Vec::new();
    let mut child_color = parent_color;
    let mut child_inherit = parent_inherit;
    let reduced = pass.reduced;
    // The paint stack of the node (M6-07): its target, which is what `paint_of` draws, and its run.
    let arg_drivers = paint_arg_drivers(node);
    let stack = node.folded.is_some().then(|| {
        let target = crate::paint_of(node).into_owned();
        node_stack(pass.prev_stacks.get(&*ident), node, target, &arg_drivers, now, reduced)
    });
    node.paint_shown = None;
    node.paint_run = None;
    // A lifecycle block (M6-08): its `starting` drivers of every field, which its entering and returning runs use.
    let blocks = node.props.iter().any(|(l, _)| &**l == "starting" || &**l == "exiting");
    let starting_drives: Vec<(Field, Driver)> = if blocks {
        Field::ALL.iter().map(|&f| (f, lifecycle_driver(node, ModifierKind::Starting, f, &drives))).collect()
    } else {
        Vec::new()
    };
    if let Some(folded) = node.folded.as_mut() {
        let c: &mut Computed = &mut folded.computed;
        let t = c.transition;
        let inherits_color = folded.inherited.contains(&"color");
        // The values as the style asks for them, before the motion writes the shown ones.
        let fresh: Vec<(Field, Option<Value>)> = Field::ALL.iter().map(|&field| (field, field.get(c))).collect();
        // Reduce Motion (#124): a node that enters with a change of geometry fades its opacity in instead, unless its
        // `starting` style sets the opacity.
        let fades_in = reduced
            && first_sight
            && from_values.as_ref().is_some_and(|values| {
                let jumps = fresh.iter().any(|(field, now_value)| {
                    !moves_under_reduced(*field) && field.get(values).is_some_and(|from| Some(from) != *now_value)
                });
                jumps && Field::Opacity.get(values) == Field::Opacity.get(c)
            });
        for (field, fresh) in fresh {
            let Some(fresh) = fresh else { continue };
            let inherited = inherits_color && field == Field::Color;
            let prop = if inherited {
                // An inherited colour is the parent's shown colour and runs no transition of its own.
                let own = match fresh {
                    Value::Color(own) => own,
                    Value::Length(_) | Value::Shadow(_) => unreachable!("the text colour is a colour"),
                };
                Prop { target: Value::Color(parent_color.unwrap_or(own)), run: None }
            } else if reduced && !moves_under_reduced(field) {
                // Reduce Motion (#124): the field shows its target at once, and no run starts on it.
                Prop { target: fresh, run: None }
            } else {
                let before = previous.iter().find(|(f, _)| *f == field).map(|(_, p)| *p);
                let drive = drives.iter().find(|(f, _)| *f == field).map(|(_, d)| *d);
                let entering = from_values.as_ref().and_then(|values| field.get(values)).filter(|from| *from != fresh);
                let fade = Transition {
                    groups: GROUP_OPACITY,
                    duration_ms: REDUCED_FADE_MS,
                    easing: Easing::Out,
                    delay_ms: 0,
                };
                let starting = starting_drives.iter().find(|(f, _)| *f == field).map_or(LIFECYCLE_DEFAULT, |(_, d)| *d);
                match (before, entering) {
                    (None, _) if fades_in && field == Field::Opacity && drive.is_none() => {
                        enter(Value::Length(0.0), fresh, fade, now, field, &mut animations)
                    }
                    (None, Some(from)) if blocks => match lifecycle_run(from, fresh, starting, now, field, false) {
                        Some(run) => begin(run, now, field, &mut animations),
                        None => Prop { target: fresh, run: None },
                    },
                    // A node that returns while its ghost runs glides from what the ghost shows (M6-08, ADR 0077).
                    (Some(b), _)
                        if blocks && b.target != fresh && matches!(b.run, Some(Run::Exit(_) | Run::ExitSpring(_))) =>
                    {
                        match lifecycle_run(b.shown(now), fresh, starting, now, field, false) {
                            Some(run) => begin(run, now, field, &mut animations),
                            None => Prop { target: fresh, run: None },
                        }
                    }
                    (None, Some(from)) if t.groups & group_of(field) != 0 && t.duration_ms > 0 => {
                        enter(from, fresh, t, now, field, &mut animations)
                    }
                    _ => animate(before, fresh, t, drive, now, field, &mut animations),
                }
            };
            if prop.run.is_some() || inherited {
                field.set(c, prop.shown(now));
            }
            props.push((field, prop));
        }
        // The runs of a popup or a panel that is not the root are the run of its own surface (#128): they do not make the
        // surface that holds it running, so that it is not presented again while only the popup moves.
        if !own_surface && props.iter().any(|(_, p)| p.run.is_some()) {
            pass.running = true;
        }
        child_color = Some(c.color);
        child_inherit = folded.inherit;
    }
    if let Some(stack) = stack {
        if !own_surface && stack.run.is_some() {
            pass.running = true;
        }
        if let Some(run) = &stack.run {
            show_run(node, run, now);
            animations.extend(run.arg_animations(now));
        }
        pass.next_stacks.insert(ident.to_string(), stack);
    }
    node.animations = animations;
    if own_surface {
        pass.next.insert(ident.to_string(), props);
        return;
    }
    for at in 0..node.children.len() {
        let child = &mut node.children[at];
        visit(pass, child, child_color, child_inherit, false);
        let child = &node.children[at];
        if node_has_modifier(element_root(child), Some(ModifierKind::Exiting)) {
            let mut leaving = child.clone();
            clear_surface_content(&mut leaving);
            let last = LastNode {
                node: leaving,
                parent: Rc::clone(&ident),
                previous: node.children[..at].iter().rev().map(|before| Rc::clone(&before.ident)).collect(),
                inherit: child_inherit,
            };
            pass.exits.insert(child.ident.to_string(), last);
        }
    }
    pass.next.insert(ident.to_string(), props);
}

/// Shows the layers of a stack run at `now` on `node`: its `paint_shown` and its `paint_run` (M6-07).
fn show_run(node: &mut Node, run: &StackRun, now: i64) {
    node.paint_shown = Some(run.shown(now));
    let clock = run.scene_clock();
    node.paint_run = Some(PaintRun { mode: run.mode_name(), progress: clock.scene_progress(now), kind: clock.kind() });
}

/// Clears the children of the popups and panels in `node`, `node` itself included (#128). Their content is the last frame of
/// their own surface, which a leaving one shows (`animate_child`): the copy of a leaving node does not need it.
fn clear_surface_content(node: &mut Node) {
    if node.kind.is_own_surface() {
        node.children.clear();
        return;
    }
    for child in &mut node.children {
        clear_surface_content(child);
    }
}

/// The run that a node glides in with (#112): the field goes from `from` (its `starting` value, held through the delay) to
/// `to` on the transition of the node. It is listed with kind `starting`.
fn enter(from: Value, to: Value, t: Transition, now: i64, field: Field, out: &mut Vec<Animation>) -> Prop {
    let run = Run::Enter(Tween { from, to, start_ms: now + t.delay_ms, duration_ms: t.duration_ms, easing: t.easing });
    begin(run, now, field, out)
}

/// Lists `run` in `out` as the animation of `field` and returns the prop that holds it.
fn begin(run: Run, now: i64, field: Field, out: &mut Vec<Animation>) -> Prop {
    out.push(Animation {
        field: Some(field),
        property: Cow::Borrowed(field.name()),
        from: run.start_value(),
        to: run.target_value(),
        progress: run.progress(now),
        kind: run.kind(),
    });
    Prop { target: run.target_value(), run: Some(run) }
}

/// The motion of a lifecycle block's field without any `~` (ADR 0077): `Ease(150ms)`.
pub const LIFECYCLE_DEFAULT: Driver = Driver::Tween { duration_ms: 150, easing: Easing::Default, delay_ms: 0 };

/// The driver of a field in a lifecycle run (M6-08, ADR 0077): the first `~` of the block `kind` (`starting` or `exiting`)
/// for the field, else the node's own driver of it (`base`), else `LIFECYCLE_DEFAULT`.
fn lifecycle_driver(node: &Node, kind: ModifierKind, field: Field, base: &[(Field, Driver)]) -> Driver {
    drivers(&node.props)
        .iter()
        .find_map(|(site, driver)| match site {
            Site::Modifier(k, name) if *k == kind && prop_fields(name).contains(&field) => Some(*driver),
            _ => None,
        })
        .or_else(|| base.iter().find(|(f, _)| *f == field).map(|(_, d)| *d))
        .unwrap_or(LIFECYCLE_DEFAULT)
}

/// The run of a lifecycle field (M6-08) from `from` to `to` with `driver`: `Enter` or `Exit` for a tween, `EnterSpring` or
/// `ExitSpring` for a spring. `None` when the driver's duration is 0 or less: the field jumps.
fn lifecycle_run(from: Value, to: Value, driver: Driver, now: i64, field: Field, exit: bool) -> Option<Run> {
    match driver {
        Driver::Tween { duration_ms, easing, delay_ms } => {
            if duration_ms <= 0 {
                return None;
            }
            let tween = Tween { from, to, start_ms: now + delay_ms, duration_ms, easing };
            Some(if exit { Run::Exit(tween) } else { Run::Enter(tween) })
        }
        Driver::Spring { duration_ms, bounce, delay_ms } => {
            if duration_ms <= 0 {
                return None;
            }
            let goal = coords(to);
            let from_c = coords(from);
            let x0: [f64; 4] = std::array::from_fn(|i| from_c[i] - goal[i]);
            let spring = Spring {
                goal,
                x0,
                v0: [0.0; 4],
                start_ms: now + delay_ms,
                duration_ms,
                bounce,
                colour: field.is_color(),
                from,
                to,
            };
            Some(if exit { Run::ExitSpring(spring) } else { Run::EnterSpring(spring) })
        }
    }
}

/// The state of one field after `now` (ADR 0067, ADR 0068). A first sight takes the target. A changed target starts a run
/// from the value shown now: a driver's run (a spring keeps the velocity it has), or a transition of a colour when the
/// field has no driver and the node has the colour group and a duration. An unchanged target goes on with its run, if the
/// run is the one the driver asks for, so a driver that disappears makes the field jump. A run still going is listed in
/// `out`.
fn animate(
    previous: Option<Prop>,
    target: Value,
    t: Transition,
    drive: Option<Driver>,
    now: i64,
    field: Field,
    out: &mut Vec<Animation>,
) -> Prop {
    let Some(previous) = previous else {
        return Prop { target, run: None };
    };
    let run = if previous.target != target {
        start(&previous, target, t, drive, now, field)
    } else {
        previous.run.filter(|run| run.driven_by(drive))
    };
    let run = run.filter(|run| !run.done(now));
    if let Some(run) = run {
        out.push(Animation {
            field: Some(field),
            property: Cow::Borrowed(field.name()),
            from: run.start_value(),
            to: run.target_value(),
            progress: run.progress(now),
            kind: run.kind(),
        });
    }
    Prop { target, run }
}

/// The run that a changed target starts (see `animate`), from the value the field shows at `now`.
fn start(previous: &Prop, target: Value, t: Transition, drive: Option<Driver>, now: i64, field: Field) -> Option<Run> {
    let from = previous.shown(now);
    match drive {
        Some(Driver::Spring { duration_ms, bounce, delay_ms }) => {
            if duration_ms <= 0 {
                return None;
            }
            let goal = coords(target);
            let x0: [f64; 4] = std::array::from_fn(|i| coords(from)[i] - goal[i]);
            let v0 = match previous.run {
                Some(Run::Spring(s)) => s.at(now).1,
                _ => [0.0; 4],
            };
            Some(Run::Spring(Spring {
                goal,
                x0,
                v0,
                start_ms: now + delay_ms,
                duration_ms,
                bounce,
                colour: field.is_color(),
                from,
                to: target,
            }))
        }
        Some(Driver::Tween { duration_ms, easing, delay_ms }) => (duration_ms > 0).then_some(Run::Tween(Tween {
            from,
            to: target,
            start_ms: now + delay_ms,
            duration_ms,
            easing,
        })),
        None => {
            // A driver that disappears jumps: no transition starts from its run.
            if matches!(previous.run, Some(Run::Spring(_)) | Some(Run::Tween(_))) {
                return None;
            }
            // The delay holds the value the field shows (the tween has not started) until `start_ms`.
            (t.groups & group_of(field) != 0 && t.duration_ms > 0).then_some(Run::Transition(Tween {
                from,
                to: target,
                start_ms: now + t.delay_ms,
                duration_ms: t.duration_ms,
                easing: t.easing,
            }))
        }
    }
}

/// Where an animation runs: a prop of the element, or the utility at an index of its `style` list (ADR 0068).
#[derive(Debug, Clone, PartialEq)]
pub enum Site {
    /// A prop of a scene field, by its name (`$spring:` and `$tween:`).
    Prop(Rc<str>),
    /// A property named by a `$motion:` prop (M6): its name may stand for several fields (`prop_fields`).
    Named(Rc<str>),
    /// The property of a modifier block (M6-07, #139): `$motion:hover:NAME`, `$motion:pressed:NAME`, `$motion:starting:NAME` or
    /// `$motion:exiting:NAME`. It drives its fields while the block holds (`field_drivers`).
    Modifier(ModifierKind, Rc<str>),
    /// An argument of a paint layer (M6-07c, ADR 0077): `$motion:paint[K].ARG`, or with `hover:` or `pressed:` before it.
    /// It drives the argument of layer `layer` while the stack runs (`paint_arg_drivers`).
    PaintArg {
        layer: usize,
        arg: Rc<str>,
        modifier: Option<ModifierKind>,
    },
    StyleItem(usize),
}

/// What drives an animation: a spring, or a tween along an easing curve, with the parameters of its record (SPEC 13).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Driver {
    /// `delay_ms` is the time the run waits after its start (M6, `Delay`): the field holds its shown value until then.
    Spring {
        duration_ms: i64,
        bounce: f64,
        delay_ms: i64,
    },
    Tween {
        duration_ms: i64,
        easing: Easing,
        delay_ms: i64,
    },
}

/// The animations of an element: each `$spring:` or `$tween:` prop that the lowering made (ADR 0068), with its site and
/// the parameters of its record. A prop of another name is not an animation, and neither is a prop whose index is not a
/// number.
pub fn drivers(props: &[(Rc<str>, Owned)]) -> Vec<(Site, Driver)> {
    props
        .iter()
        .filter_map(|(label, value)| {
            if let Some(rest) = label.strip_prefix("$spring:") {
                Some((site(rest)?, spring(value)))
            } else if let Some(rest) = label.strip_prefix("$motion:") {
                Some((motion_site(rest), motion_driver(value)))
            } else {
                let rest = label.strip_prefix("$tween:")?;
                Some((site(rest)?, tween(value)))
            }
        })
        .collect()
}

/// The site of a `$motion:` prop, without its prefix: `hover:`, `pressed:`, `starting:` or `exiting:` for a modifier block, then a paint argument
/// (`paint[K].ARG`, M6-07c) or the name of a prop.
fn motion_site(rest: &str) -> Site {
    let (modifier, name) = if let Some(name) = rest.strip_prefix("hover:") {
        (Some(ModifierKind::Hover), name)
    } else if let Some(name) = rest.strip_prefix("pressed:") {
        (Some(ModifierKind::Pressed), name)
    } else if let Some(name) = rest.strip_prefix("starting:") {
        (Some(ModifierKind::Starting), name)
    } else if let Some(name) = rest.strip_prefix("exiting:") {
        (Some(ModifierKind::Exiting), name)
    } else {
        (None, rest)
    };
    if let Some((layer, arg)) = paint_arg_name(name) {
        return Site::PaintArg { layer, arg: Rc::from(arg), modifier };
    }
    match modifier {
        Some(kind) => Site::Modifier(kind, Rc::from(name)),
        None => Site::Named(Rc::from(name)),
    }
}

/// The layer and the argument of a paint argument's name, `paint[K].ARG` (M6-07c).
fn paint_arg_name(name: &str) -> Option<(usize, &str)> {
    let (layer, arg) = name.strip_prefix("paint[")?.split_once("].")?;
    Some((layer.parse().ok()?, arg))
}

/// The driver of a prelude `Motion` (M6, ADR 0077): the presets of ADR 0068, a spring of its own, a curve, or a motion after
/// a delay (the delays add up).
fn motion_driver(value: &Owned) -> Driver {
    let spring_preset = |bounce: f64| Driver::Spring { duration_ms: 500, bounce, delay_ms: 0 };
    match value.tag() {
        0 => spring_preset(0.0),
        1 => spring_preset(0.15),
        2 => spring_preset(0.3),
        3 => spring(&value.payload()[0]),
        tag => {
            let parts = value.payload();
            let curve = |easing: Easing| Driver::Tween { duration_ms: payload_ms(&parts[0]), easing, delay_ms: 0 };
            match tag {
                4 => curve(Easing::Default),
                5 => curve(Easing::In),
                6 => curve(Easing::Out),
                7 => curve(Easing::InOut),
                8 => curve(Easing::Linear),
                _ => {
                    // `Delay(d, m)`: the motion of `m`, after `d` more.
                    let delay = payload_ms(&parts[0]);
                    let inner = motion_driver(&parts[1]);
                    match inner {
                        Driver::Spring { duration_ms, bounce, delay_ms } => {
                            Driver::Spring { duration_ms, bounce, delay_ms: delay_ms + delay }
                        }
                        Driver::Tween { duration_ms, easing, delay_ms } => {
                            Driver::Tween { duration_ms, easing, delay_ms: delay_ms + delay }
                        }
                    }
                }
            }
        }
    }
}

/// A `Duration` value in ms; a negative one is 0.
fn payload_ms(duration: &Owned) -> i64 {
    (duration.words()[0] as i64).max(0)
}

/// The fields a named property drives (M6): `padding` its four sides, `padding_x` left and right, `size` the text size, ...
/// A name that is no field drives none, so a paint (M6-07) jumps.
fn prop_fields(name: &str) -> Vec<Field> {
    let sides = |prefix: &str, top: Field, right: Field, bottom: Field, left: Field| match name {
        n if n == prefix => vec![top, right, bottom, left],
        n if n == format!("{prefix}_x") => vec![right, left],
        n if n == format!("{prefix}_y") => vec![top, bottom],
        _ => Vec::new(),
    };
    let four = sides("padding", Field::PaddingTop, Field::PaddingRight, Field::PaddingBottom, Field::PaddingLeft);
    if !four.is_empty() {
        return four;
    }
    let four = sides("margin", Field::MarginTop, Field::MarginRight, Field::MarginBottom, Field::MarginLeft);
    if !four.is_empty() {
        return four;
    }
    match name {
        "size" => vec![Field::TextSize],
        "translate_x" => vec![Field::TranslateX],
        "translate_y" => vec![Field::TranslateY],
        _ => field_named(name).into_iter().collect(),
    }
}

/// The site of an animation prop: `style:K` is the utility at index `K`, anything else is the prop of that name.
fn site(rest: &str) -> Option<Site> {
    match rest.strip_prefix("style:") {
        Some(index) => index.parse().ok().map(Site::StyleItem),
        None => Some(Site::Prop(Rc::from(rest))),
    }
}

/// The driver of a `Spring` record. A bounce outside `0.0..=0.99` is clamped.
fn spring(record: &Owned) -> Driver {
    Driver::Spring {
        duration_ms: duration_ms(record),
        bounce: float(&record.field("bounce")).clamp(0.0, 0.99),
        delay_ms: 0,
    }
}

/// The driver of a `Tween` record.
fn tween(record: &Owned) -> Driver {
    Driver::Tween { duration_ms: duration_ms(record), easing: easing(&record.field("easing")), delay_ms: 0 }
}

/// The `duration` field of a `Spring` or `Tween` record, in ms; a negative one is 0.
fn duration_ms(record: &Owned) -> i64 {
    (record.field("duration").words()[0] as i64).max(0)
}

/// A `float` (or `Length`) value: its bits.
fn float(value: &Owned) -> f64 {
    f64::from_bits(value.words()[0])
}

/// The easing of a `Style` value: the number of the `ease` utility (`ease_out` is 2). Any other value is the default curve.
fn easing(style: &Owned) -> Easing {
    match UTILITIES.get(style.tag() as usize) {
        Some(spec) if spec.variant == "Ease" => match style.payload().into_iter().next() {
            Some(n) => Easing::from_int(n.words()[0] as i64),
            None => Easing::Default,
        },
        _ => Easing::Default,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style;
    use crate::{Bounds, Kind};

    const RED: [u8; 4] = [0xff, 0, 0, 0xff];
    const BLUE: [u8; 4] = [0, 0, 0xff, 0xff];
    const GREEN: [u8; 4] = [0, 0xff, 0, 0xff];
    const LINEAR_200: Transition = Transition { groups: 1, duration_ms: 200, easing: Easing::Linear, delay_ms: 0 };

    /// A box whose background is `background` and whose transition is `transition`, with no children.
    fn node(background: [u8; 4], transition: Transition) -> Node {
        let computed = Computed { background, transition, ..style::NONE };
        let folded =
            style::Folded { entries: Vec::new(), computed, inherited: Vec::new(), inherit: style::Inherit::default() };
        Node {
            kind: Kind::Box,
            props: Vec::new(),
            deps: Vec::new(),
            children: Vec::new(),
            bounds: Bounds::default(),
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

    fn background(node: &Node) -> [u8; 4] {
        node.folded.as_ref().expect("a built-in node").computed.background
    }

    #[test]
    fn grey_round_trips_exactly() {
        for v in 0..=255u8 {
            assert_eq!(from_oklab(to_oklab([v, v, v])), [v, v, v], "grey {v}");
        }
    }

    #[test]
    fn white_has_lightness_one() {
        assert!((to_oklab([255, 255, 255])[0] - 1.0).abs() < 1e-6);
    }

    /// A shadow transition from `shadow_none` to `shadow_md` at half time has half the alpha of the layers: the missing
    /// layers are the layers of `shadow_md` with a transparent colour (ADR 0070).
    #[test]
    fn a_shadow_fades_in_from_none_at_half_time() {
        let md = style::ShadowSpec {
            layers: [
                style::ShadowLayer { x: 0.0, y: 4.0, blur: 6.0, spread: -1.0, color: [0, 0, 0, 26] },
                style::ShadowLayer { x: 0.0, y: 2.0, blur: 4.0, spread: -2.0, color: [0, 0, 0, 26] },
            ],
            count: 2,
        };
        let half = blend(Value::Shadow(None), Value::Shadow(Some(md)), 0.5);
        let Value::Shadow(Some(half)) = half else {
            panic!("two layers at half time");
        };
        assert_eq!(half.count, 2);
        for (layer, target) in half.list().iter().zip(md.list()) {
            assert_eq!((layer.x, layer.y, layer.blur, layer.spread), (target.x, target.y, target.blur, target.spread));
            assert_eq!(layer.color[3], 13, "half the alpha of 26");
        }
        assert_eq!(blend(Value::Shadow(None), Value::Shadow(None), 0.5), Value::Shadow(None));
    }

    #[test]
    fn mix_is_the_ends_at_zero_and_one() {
        assert_eq!(mix(RED, BLUE, 0.0), RED);
        assert_eq!(mix(RED, BLUE, 1.0), BLUE);
    }

    /// Mixing with a transparent colour keeps the hue of the opaque one: red at half alpha, within 1 LSB.
    #[test]
    fn mixing_with_transparent_keeps_the_hue() {
        let half = mix(RED, [0, 0, 0, 0], 0.5);
        assert!(half[0] >= 254 && half[1] <= 1 && half[2] <= 1, "still red: {half:?}");
        assert!((i32::from(half[3]) - 128).abs() <= 1, "half alpha: {half:?}");
    }

    #[test]
    fn ease_has_exact_ends_and_out_is_above_the_line_at_the_middle() {
        for easing in [Easing::Default, Easing::In, Easing::Out, Easing::InOut, Easing::Linear] {
            assert_eq!(ease(easing, 0.0), 0.0);
            assert!((ease(easing, 1.0) - 1.0).abs() < 1e-9);
        }
        assert!(ease(Easing::Out, 0.5) > 0.5);
        let mut last = 0.0;
        for i in 0..=100 {
            let y = ease(Easing::InOut, f64::from(i) / 100.0);
            assert!(y + 1e-12 >= last, "monotonic at {i}");
            last = y;
        }
    }

    /// A first sight takes its value and animates nothing; a change at t=0 with a 200ms linear transition shows the middle
    /// colour at 100ms and the target at 200ms, with no animation left.
    #[test]
    fn a_change_runs_a_transition_and_ends_on_the_target() {
        let mut motion = Motion::default();
        assert!(!motion.step(&mut node(RED, LINEAR_200), 0), "first sight does not animate");
        let mut n = node(BLUE, LINEAR_200);
        assert!(motion.step(&mut n, 0));
        assert_eq!(n.animations.len(), 1);
        assert_eq!(n.animations[0].kind, "transition");
        let mut n = node(BLUE, LINEAR_200);
        assert!(motion.step(&mut n, 100));
        assert_eq!(background(&n), mix(RED, BLUE, 0.5));
        assert_eq!(n.animations[0].progress, 0.5);
        let mut n = node(BLUE, LINEAR_200);
        assert!(!motion.step(&mut n, 200), "the transition is over at its end");
        assert_eq!(background(&n), BLUE);
        assert!(n.animations.is_empty());
    }

    /// A change in the middle of a transition starts from the colour shown then, with the full duration.
    #[test]
    fn an_interrupted_transition_starts_from_the_shown_colour() {
        let mut motion = Motion::default();
        motion.step(&mut node(RED, LINEAR_200), 0);
        motion.step(&mut node(BLUE, LINEAR_200), 0);
        motion.step(&mut node(BLUE, LINEAR_200), 100);
        let shown = mix(RED, BLUE, 0.5);
        let mut n = node(GREEN, LINEAR_200);
        assert!(motion.step(&mut n, 100));
        assert_eq!(background(&n), shown, "the shown colour is the start");
        assert_eq!(n.animations[0].from, Value::Color(shown));
        assert_eq!(n.animations[0].to, Value::Color(GREEN));
        let mut n = node(GREEN, LINEAR_200);
        motion.step(&mut n, 200);
        assert_eq!(background(&n), mix(shown, GREEN, 0.5), "half of the full 200ms later");
    }

    /// A box with the computed values `c` (its background and transition are read from them).
    fn with_computed(c: Computed) -> Node {
        let mut n = node(c.background, c.transition);
        n.folded.as_mut().expect("a built-in node").computed = c;
        n
    }

    /// `delay_ms` holds the value the field shows until the delay has passed, then the transition runs (#111). The run is
    /// listed from the change with progress 0.
    #[test]
    fn a_delay_holds_the_from_value_then_runs() {
        let t = Transition { groups: 1, duration_ms: 200, easing: Easing::Linear, delay_ms: 100 };
        let mut motion = Motion::default();
        motion.step(&mut node(RED, t), 0);
        motion.step(&mut node(BLUE, t), 0);
        let mut n = node(BLUE, t);
        assert!(motion.step(&mut n, 50));
        assert_eq!(background(&n), RED, "the from value during the delay");
        assert_eq!(n.animations[0].progress, 0.0);
        let mut n = node(BLUE, t);
        assert!(motion.step(&mut n, 200));
        assert_eq!(background(&n), mix(RED, BLUE, 0.5), "100ms into a run of 200ms");
        let mut n = node(BLUE, t);
        assert!(!motion.step(&mut n, 300), "the run ends at delay + duration");
        assert_eq!(background(&n), BLUE);
    }

    /// The transform group (8) interpolates the translate and the scale (#111).
    #[test]
    fn the_transform_group_interpolates_translate() {
        let t = Transition { groups: 8, duration_ms: 200, easing: Easing::Linear, delay_ms: 0 };
        let mut c = style::NONE;
        c.transition = t;
        let mut motion = Motion::default();
        motion.step(&mut with_computed(c), 0);
        c.translate = [8.0, 0.0];
        c.scale = 0.5;
        let mut n = with_computed(c);
        assert!(motion.step(&mut n, 0));
        let mut n = with_computed(c);
        assert!(motion.step(&mut n, 100));
        let shown = n.folded.as_ref().expect("a built-in node").computed;
        assert!((shown.translate[0] - 4.0).abs() < 1e-6, "halfway: {:?}", shown.translate);
        assert!((shown.scale - 0.75).abs() < 1e-6, "halfway: {}", shown.scale);
    }

    /// The layout group (16) animates the lengths: the padding interpolates, and the run is listed as a transition (#111).
    #[test]
    fn the_layout_group_animates_padding() {
        let t = Transition { groups: 16, duration_ms: 200, easing: Easing::Linear, delay_ms: 0 };
        let mut c = style::NONE;
        c.transition = t;
        let mut motion = Motion::default();
        motion.step(&mut with_computed(c), 0);
        c.padding = [8.0; 4];
        let mut n = with_computed(c);
        assert!(motion.step(&mut n, 0));
        assert_eq!(n.animations[0].property, "padding_top");
        let mut n = with_computed(c);
        assert!(motion.step(&mut n, 100));
        let shown = n.folded.as_ref().expect("a built-in node").computed;
        assert!((shown.padding[0] - 4.0).abs() < 1e-6, "halfway: {:?}", shown.padding);
    }

    /// `transition_none` (0) jumps: no run starts, and the new value is shown at once (#111).
    #[test]
    fn transition_none_jumps() {
        let t = Transition { groups: 0, duration_ms: 150, easing: Easing::Default, delay_ms: 0 };
        let mut motion = Motion::default();
        motion.step(&mut node(RED, t), 0);
        let mut n = node(BLUE, t);
        assert!(!motion.step(&mut n, 0));
        assert_eq!(background(&n), BLUE);
        assert!(n.animations.is_empty());
    }

    /// Every field reads back what it writes, and it is the field of its own name (`computed_json`'s names).
    #[test]
    fn every_field_reads_back_what_it_writes() {
        let mut c = style::NONE;
        c.width = Some(1.0);
        c.height = Some(1.0);
        c.min_width = Some(1.0);
        c.min_height = Some(1.0);
        c.max_width = Some(1.0);
        c.max_height = Some(1.0);
        c.gradient = Some(style::Gradient { direction: 2, from: [0; 4], via: Some([0; 4]), to: [0; 4] });
        for (i, field) in Field::ALL.into_iter().enumerate() {
            let layer = style::ShadowLayer { x: 1.0, y: 2.0, blur: 3.0, spread: 0.0, color: [1, 2, 3, 255] };
            let value = match field {
                Field::Shadow => Value::Shadow(Some(style::ShadowSpec { layers: [layer; 2], count: 1 })),
                _ if field.is_color() => Value::Color([i as u8, 2, 3, 255]),
                _ => Value::Length(i as f32 + 0.5),
            };
            field.set(&mut c, value);
            assert_eq!(field.get(&c), Some(value), "{}", field.name());
        }
        assert_eq!(Field::ALL.len(), 32);
        let names: std::collections::HashSet<&str> = Field::ALL.iter().map(|f| f.name()).collect();
        assert_eq!(names.len(), Field::ALL.len(), "the names are unique");
    }

    /// An optional length that is not set has no value, so it is never animated.
    #[test]
    fn an_unset_optional_length_has_no_value() {
        let c = style::NONE;
        assert_eq!(c.width, None);
        assert_eq!(Field::Width.get(&c), None);
        assert_eq!(Field::MaxHeight.get(&c), None);
        assert_eq!(Field::Gap.get(&c), Some(Value::Length(0.0)));
    }

    /// Reduce Motion (#124): a translate transition jumps to its target at once and runs nothing. Without Reduce Motion the same
    /// change runs (the control).
    #[test]
    fn reduced_a_translate_transition_jumps() {
        let t = Transition { groups: 8, duration_ms: 200, easing: Easing::Linear, delay_ms: 0 };
        let mut c = style::NONE;
        c.transition = t;
        let mut motion = Motion::new(true);
        motion.step(&mut with_computed(c), 0);
        c.translate = [8.0, 0.0];
        let mut n = with_computed(c);
        assert!(!motion.step(&mut n, 0), "no run under Reduce Motion");
        assert_eq!(n.folded.as_ref().expect("a built-in node").computed.translate, [8.0, 0.0], "the target at once");
        assert!(n.animations.is_empty());
        let mut control = Motion::new(false);
        control.step(&mut with_computed(style::NONE), 0);
        let mut n = with_computed(c);
        assert!(control.step(&mut n, 0), "the same change runs with Reduce Motion off");
    }

    /// Reduce Motion (#124): a width driven by a spring jumps to its target, and no spring runs (the control runs one).
    #[test]
    fn reduced_a_width_spring_jumps() {
        use kachel_ir::Ty;
        use kachel_rt::typeinfo::type_info;
        let ty = Ty::Record(vec![("bounce".into(), Ty::Float), ("duration".into(), Ty::Duration)], None);
        let spring = Owned::new(vec![0.0f64.to_bits(), 300u64], type_info(&ty));
        let driven = |width: f32| {
            let mut c = style::NONE;
            c.width = Some(width);
            let mut n = with_computed(c);
            n.props = vec![(Rc::from("$spring:width"), spring.clone())];
            n
        };
        let mut motion = Motion::new(true);
        motion.step(&mut driven(100.0), 0);
        let mut n = driven(200.0);
        assert!(!motion.step(&mut n, 0), "no spring under Reduce Motion");
        assert_eq!(n.folded.as_ref().expect("a built-in node").computed.width, Some(200.0));
        assert!(n.animations.is_empty());
        let mut control = Motion::new(false);
        control.step(&mut driven(100.0), 0);
        assert!(control.step(&mut driven(200.0), 0), "the spring runs with Reduce Motion off");
    }

    /// Reduce Motion (#124): a colour transition still runs for its full duration, half-way at 100 ms of 200.
    #[test]
    fn reduced_a_colour_transition_still_runs() {
        let mut motion = Motion::new(true);
        motion.step(&mut node(RED, LINEAR_200), 0);
        assert!(motion.step(&mut node(BLUE, LINEAR_200), 0), "the colour runs");
        let mut n = node(BLUE, LINEAR_200);
        assert!(motion.step(&mut n, 100));
        assert_eq!(background(&n), mix(RED, BLUE, 0.5));
        let mut n = node(BLUE, LINEAR_200);
        assert!(!motion.step(&mut n, 200));
        assert_eq!(background(&n), BLUE);
    }

    /// Without the colour group the change is a jump.
    #[test]
    fn a_change_without_a_transition_jumps() {
        let mut motion = Motion::default();
        let none = Transition { groups: 0, ..LINEAR_200 };
        motion.step(&mut node(RED, none), 0);
        let mut n = node(BLUE, none);
        assert!(!motion.step(&mut n, 0));
        assert_eq!(background(&n), BLUE);
    }
}

#[cfg(test)]
mod driver_tests {
    use super::*;
    use kachel_ir::Ty;
    use kachel_rt::build::variant;
    use kachel_rt::typeinfo::{install_enums, type_info, EnumDecl};

    /// A `Spring` value: the record `{bounce: float, duration: Duration}`, its fields in label order.
    fn spring_record(duration_ms: i64, bounce: f64) -> Owned {
        let ty = Ty::Record(vec![("bounce".into(), Ty::Float), ("duration".into(), Ty::Duration)], None);
        Owned::new(vec![bounce.to_bits(), duration_ms as u64], type_info(&ty))
    }

    /// A `Tween`-shaped record whose `easing` holds a word that is no `Style` tag: the default curve.
    fn tween_record(duration_ms: i64) -> Owned {
        let ty = Ty::Record(vec![("duration".into(), Ty::Duration), ("easing".into(), Ty::Int)], None);
        Owned::new(vec![duration_ms as u64, u64::MAX], type_info(&ty))
    }

    fn label(name: &str) -> Rc<str> {
        Rc::from(name)
    }

    #[test]
    fn a_spring_prop_is_a_driver_of_its_prop() {
        let props = vec![(label("$spring:width"), spring_record(500, 0.15))];
        assert_eq!(
            drivers(&props),
            vec![(Site::Prop(label("width")), Driver::Spring { duration_ms: 500, bounce: 0.15, delay_ms: 0 })]
        );
    }

    #[test]
    fn a_style_index_is_the_site_of_a_tween() {
        let props = vec![(label("$tween:style:2"), tween_record(200))];
        assert_eq!(
            drivers(&props),
            vec![(Site::StyleItem(2), Driver::Tween { duration_ms: 200, easing: Easing::Default, delay_ms: 0 })]
        );
    }

    #[test]
    fn a_negative_duration_is_zero_and_the_bounce_is_clamped() {
        let props = vec![
            (label("$spring:width"), spring_record(-40, 2.0)),
            (label("$spring:height"), spring_record(300, -1.0)),
        ];
        assert_eq!(
            drivers(&props),
            vec![
                (Site::Prop(label("width")), Driver::Spring { duration_ms: 0, bounce: 0.99, delay_ms: 0 }),
                (Site::Prop(label("height")), Driver::Spring { duration_ms: 300, bounce: 0.0, delay_ms: 0 }),
            ]
        );
    }

    #[test]
    fn other_props_and_bad_indexes_are_no_animation() {
        let props = vec![
            (label("width"), spring_record(500, 0.0)),
            (label("$spring:style:x"), spring_record(500, 0.0)),
            (label("$unknown:width"), spring_record(500, 0.0)),
        ];
        assert_eq!(drivers(&props), Vec::new());
    }

    /// The id of the test's `Motion` enum: any id that no other test installs.
    const MOTION_ENUM: usize = 77;

    /// A value of the prelude enum `Motion` (ADR 0077) with tag `tag`, its payload parts and their words.
    fn motion_value(tag: u64, parts: Vec<(Ty, Vec<bool>)>, words: Vec<u64>) -> Owned {
        install_enums(&[EnumDecl {
            id: MOTION_ENUM,
            variants: [
                "Smooth",
                "Snappy",
                "Bouncy",
                "Spring",
                "Ease",
                "EaseIn",
                "EaseOut",
                "EaseInOut",
                "Linear",
                "Delay",
            ]
            .iter()
            .enumerate()
            .map(|(i, name)| (name.to_string(), i))
            .collect(),
        }]);
        let info = type_info(&motion_ty());
        Owned::new(variant(info, tag, parts, &words), info)
    }

    fn motion_ty() -> Ty {
        Ty::Enum { id: MOTION_ENUM, name: "Motion".to_string(), args: Vec::new() }
    }

    /// A preset of `Motion` (a fieldless variant).
    fn preset(tag: u64) -> Owned {
        motion_value(tag, Vec::new(), Vec::new())
    }

    /// `Ease`, `Linear` and the other curves: a `Duration` payload in ms.
    fn curve(tag: u64, duration_ms: u64) -> Owned {
        motion_value(tag, vec![(Ty::Duration, vec![false])], vec![duration_ms])
    }

    /// `Spring({duration, bounce})`: the record of its payload, its fields in label order.
    fn spring_motion(duration_ms: u64, bounce: f64) -> Owned {
        let record = Ty::Record(vec![("bounce".into(), Ty::Float), ("duration".into(), Ty::Duration)], None);
        motion_value(3, vec![(record, vec![false, false])], vec![bounce.to_bits(), duration_ms])
    }

    /// `Delay(duration, motion)`: the inner motion is shared into the variant object.
    fn delay(duration_ms: u64, inner: Owned) -> Owned {
        let inner_word = inner.clone().into_words()[0];
        motion_value(9, vec![(Ty::Duration, vec![false]), (motion_ty(), vec![true])], vec![duration_ms, inner_word])
    }

    #[test]
    fn the_presets_are_springs_of_adr_0068() {
        let props =
            vec![(label("$motion:a"), preset(0)), (label("$motion:b"), preset(1)), (label("$motion:c"), preset(2))];
        assert_eq!(
            drivers(&props),
            vec![
                (Site::Named(label("a")), Driver::Spring { duration_ms: 500, bounce: 0.0, delay_ms: 0 }),
                (Site::Named(label("b")), Driver::Spring { duration_ms: 500, bounce: 0.15, delay_ms: 0 }),
                (Site::Named(label("c")), Driver::Spring { duration_ms: 500, bounce: 0.3, delay_ms: 0 }),
            ]
        );
    }

    #[test]
    fn a_motion_spring_record_is_a_spring_of_its_duration_and_bounce() {
        let props = vec![(label("$motion:width"), spring_motion(300, 2.0))];
        assert_eq!(
            drivers(&props),
            vec![(Site::Named(label("width")), Driver::Spring { duration_ms: 300, bounce: 0.99, delay_ms: 0 })]
        );
    }

    #[test]
    fn a_linear_curve_is_a_tween_with_its_duration() {
        let props = vec![(label("$motion:padding"), curve(8, 200))];
        assert_eq!(
            drivers(&props),
            vec![(
                Site::Named(label("padding")),
                Driver::Tween { duration_ms: 200, easing: Easing::Linear, delay_ms: 0 }
            )]
        );
    }

    #[test]
    fn delays_add_up_and_hold_the_motion_they_wrap() {
        let props = vec![
            (label("$motion:width"), delay(100, curve(4, 50))),
            (label("$motion:height"), delay(100, delay(50, curve(8, 200)))),
        ];
        assert_eq!(
            drivers(&props),
            vec![
                (
                    Site::Named(label("width")),
                    Driver::Tween { duration_ms: 50, easing: Easing::Default, delay_ms: 100 }
                ),
                (
                    Site::Named(label("height")),
                    Driver::Tween { duration_ms: 200, easing: Easing::Linear, delay_ms: 150 }
                ),
            ]
        );
    }

    #[test]
    fn a_delayed_spring_motion_keeps_its_delay() {
        let props = vec![(label("$motion:width"), delay(100, spring_motion(500, 0.0)))];
        assert_eq!(
            drivers(&props),
            vec![(Site::Named(label("width")), Driver::Spring { duration_ms: 500, bounce: 0.0, delay_ms: 100 })]
        );
    }

    #[test]
    fn a_motion_names_the_fields_of_its_property() {
        assert_eq!(
            prop_fields("padding"),
            vec![Field::PaddingTop, Field::PaddingRight, Field::PaddingBottom, Field::PaddingLeft]
        );
        assert_eq!(prop_fields("padding_x"), vec![Field::PaddingRight, Field::PaddingLeft]);
        assert_eq!(prop_fields("padding_y"), vec![Field::PaddingTop, Field::PaddingBottom]);
        assert_eq!(prop_fields("padding_top"), vec![Field::PaddingTop]);
        assert_eq!(prop_fields("margin_x"), vec![Field::MarginRight, Field::MarginLeft]);
        assert_eq!(prop_fields("size"), vec![Field::TextSize]);
        assert_eq!(prop_fields("translate_x"), vec![Field::TranslateX]);
        assert_eq!(prop_fields("width"), vec![Field::Width]);
        assert_eq!(prop_fields("paint"), Vec::new(), "a paint jumps for now (M6-07)");
    }

    /// A box with the props `props`, hovered and pressed as given. It has no style and no children.
    fn boxed(props: Vec<(Rc<str>, Owned)>, hovered: bool, pressed: bool) -> Node {
        Node {
            kind: crate::Kind::Box,
            props,
            deps: Vec::new(),
            children: Vec::new(),
            bounds: crate::Bounds::default(),
            painted: crate::Bounds::default(),
            paint_scale: 1.0,
            hovered,
            pressed,
            focused: false,
            paint: Vec::new(),
            folded: None,
            animations: Vec::new(),
            ident: Rc::from("0"),
            exiting: false,
            paint_shown: None,
            paint_run: None,
        }
    }

    #[test]
    fn a_block_that_holds_drives_its_field_over_the_base_motion() {
        let props = vec![
            (label("$motion:color"), curve(4, 300)),
            (label("$motion:hover:color"), curve(4, 50)),
            (label("$motion:pressed:color"), curve(8, 10)),
        ];
        let color_driver =
            |node: &Node| field_drivers(node).into_iter().find(|(f, _)| *f == Field::Color).map(|(_, d)| d);
        let tween = |duration_ms: i64, easing: Easing| Some(Driver::Tween { duration_ms, easing, delay_ms: 0 });
        assert_eq!(
            color_driver(&boxed(props.clone(), false, false)),
            tween(300, Easing::Default),
            "idle: the base motion"
        );
        assert_eq!(
            color_driver(&boxed(props.clone(), true, false)),
            tween(50, Easing::Default),
            "hovered: the hover block"
        );
        assert_eq!(
            color_driver(&boxed(props.clone(), true, true)),
            tween(10, Easing::Linear),
            "pressed wins over hover"
        );
    }
}

#[cfg(test)]
mod spring_tests {
    use super::*;

    const SPRING: Driver = Driver::Spring { duration_ms: 500, bounce: 0.3, delay_ms: 0 };
    const NO_TRANSITION: Transition = Transition { groups: 0, duration_ms: 0, easing: Easing::Default, delay_ms: 0 };

    /// One frame of `field` at `now`: the state `before` moves towards `target` under `drive`.
    fn frame(before: Prop, target: Value, drive: Driver, field: Field, now: i64) -> Prop {
        animate(Some(before), target, NO_TRANSITION, Some(drive), now, field, &mut Vec::new())
    }

    fn length(p: &Prop, now: i64) -> f32 {
        match p.shown(now) {
            Value::Length(x) => x,
            Value::Color(_) | Value::Shadow(_) => panic!("a length"),
        }
    }

    /// The spring run of a prop, which must have one.
    fn spring_of(p: &Prop) -> Spring {
        match p.run {
            Some(Run::Spring(s)) => s,
            other => panic!("a spring run, got {other:?}"),
        }
    }

    /// Frames of 16 ms from 0 to `until` towards `target`, starting at `from`; returns the last prop and the largest length
    /// shown (for a length field).
    fn drive_to(from: Value, target: Value, drive: Driver, field: Field, until: i64) -> (Prop, f32) {
        let mut p = Prop { target: from, run: None };
        let mut largest = f32::MIN;
        for now in (0..=until).step_by(16) {
            p = frame(p, target, drive, field, now);
            if let Value::Length(x) = p.shown(now) {
                largest = largest.max(x);
            }
        }
        (p, largest)
    }

    #[test]
    fn a_delayed_spring_shows_its_from_value_with_no_velocity_until_it_starts() {
        let delayed = Driver::Spring { duration_ms: 500, bounce: 0.3, delay_ms: 100 };
        let before = Prop { target: Value::Length(40.0), run: None };
        let p = frame(before, Value::Length(200.0), delayed, Field::Width, 0);
        assert_eq!(length(&p, 0), 40.0);
        assert_eq!(length(&p, 99), 40.0, "held through the delay");
        let (_, velocity) = spring_of(&p).at(99);
        assert!(velocity.iter().all(|v| v.abs() < 1e-9), "no velocity before the start: {velocity:?}");
        assert!(length(&p, 200) > 40.0, "the spring runs after its delay");
    }

    #[test]
    fn a_spring_overshoots_and_settles_exactly_on_its_target() {
        let (p, largest) = drive_to(Value::Length(0.0), Value::Length(100.0), SPRING, Field::Width, 3000);
        assert!(largest > 100.0, "bounce 0.3 overshoots the target: {largest}");
        assert!(p.run.is_none(), "the spring has settled by 3000 ms");
        assert_eq!(p.shown(3000), Value::Length(100.0));
    }

    #[test]
    fn a_spring_without_bounce_never_overshoots() {
        let flat = Driver::Spring { duration_ms: 500, bounce: 0.0, delay_ms: 0 };
        let (_, largest) = drive_to(Value::Length(0.0), Value::Length(100.0), flat, Field::Width, 3000);
        assert!(largest <= 100.0 + 1e-4, "critically damped: {largest}");
    }

    /// A retarget at half time keeps the position and the velocity: the new run starts where the old one is.
    #[test]
    fn a_retarget_keeps_the_position_and_the_velocity() {
        let mut p = Prop { target: Value::Length(0.0), run: None };
        for now in (0..=250).step_by(10) {
            p = frame(p, Value::Length(100.0), SPRING, Field::Width, now);
        }
        let before = length(&p, 250);
        let v_before = spring_of(&p).at(250).1[0];
        let q = frame(p, Value::Length(0.0), SPRING, Field::Width, 250);
        assert!((length(&q, 250) - before).abs() < 1e-4, "the position is continuous");
        assert!((spring_of(&q).at(250).1[0] - v_before).abs() < 1e-9, "the velocity is continuous");
    }

    /// The analytic velocity is the derivative of the analytic position, for an oscillating and a critically damped spring.
    #[test]
    fn the_velocity_is_the_finite_difference_of_the_position() {
        for bounce in [0.3, 0.0] {
            let s = Spring {
                goal: [0.0; 4],
                x0: [-100.0, 0.0, 0.0, 0.0],
                v0: [5.0, 0.0, 0.0, 0.0],
                start_ms: 0,
                duration_ms: 500,
                bounce,
                colour: false,
                from: Value::Length(0.0),
                to: Value::Length(100.0),
            };
            let h = 1e-5;
            for t in [0.01, 0.1, 0.25, 0.4] {
                let (xp, _) = s.channel(-100.0, 5.0, t + h);
                let (xm, _) = s.channel(-100.0, 5.0, t - h);
                let (_, v) = s.channel(-100.0, 5.0, t);
                let finite = (xp - xm) / (2.0 * h);
                assert!((finite - v).abs() < 1e-3 * v.abs().max(1.0), "bounce {bounce} at {t}s: {finite} vs {v}");
            }
        }
    }

    #[test]
    fn a_tween_is_halfway_at_half_its_duration_with_a_linear_curve() {
        let linear = Driver::Tween { duration_ms: 200, easing: Easing::Linear, delay_ms: 0 };
        let start = Prop { target: Value::Length(0.0), run: None };
        let p = frame(start, Value::Length(100.0), linear, Field::Width, 0);
        assert_eq!(p.shown(100), Value::Length(50.0));
    }

    #[test]
    fn a_colour_spring_ends_exactly_on_the_target_colour() {
        let red = Value::Color([255, 0, 0, 255]);
        let blue = Value::Color([0, 0, 255, 255]);
        let (p, _) = drive_to(red, blue, SPRING, Field::Background, 3000);
        assert!(p.run.is_none());
        assert_eq!(p.shown(3000), blue);
    }

    /// A field whose driver disappears (its prop has none any more) jumps to the new target.
    #[test]
    fn a_driver_that_disappears_makes_the_field_jump() {
        let p = frame(Prop { target: Value::Length(0.0), run: None }, Value::Length(100.0), SPRING, Field::Width, 0);
        assert!(p.run.is_some());
        let mut out = Vec::new();
        let q = animate(Some(p), Value::Length(50.0), NO_TRANSITION, None, 100, Field::Width, &mut out);
        assert!(q.run.is_none());
        assert_eq!(q.shown(100), Value::Length(50.0));
        assert!(out.is_empty());
    }

    #[test]
    fn a_utility_names_the_fields_it_writes() {
        use crate::style::field_names;
        assert_eq!(field_names("bg"), vec!["background"]);
        assert_eq!(field_names("mx"), vec!["margin_right", "margin_left"]);
        assert_eq!(field_names("w"), vec!["width"]);
        assert!(field_names("grow").is_empty());
    }
}

#[cfg(test)]
mod stack_tests {
    use super::*;

    const BLACK: [u8; 4] = [0, 0, 0, 255];
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    fn border(width: f32, color: [u8; 4]) -> PaintItem {
        PaintItem::Border { widths: [width; 4], color }
    }

    /// A linear driver of 200 ms, without a delay.
    fn linear() -> Option<Driver> {
        Some(Driver::Tween { duration_ms: 200, easing: Easing::Linear, delay_ms: 0 })
    }

    /// The stack of a frame at `now` towards `target`, from `prev` (no run is started at the first sight).
    fn frame(prev: Option<&StackProp>, target: Vec<PaintItem>, now: i64) -> StackProp {
        stack_frame(prev, target, linear(), &[], now, false)
    }

    /// A glide halfway between two borders is the middle width (M6-07).
    #[test]
    fn a_glide_halfway_between_two_borders_is_the_middle_width() {
        let first = frame(None, vec![border(2.0, BLACK)], 0);
        let second = frame(Some(&first), vec![border(6.0, WHITE)], 0);
        let shown = second.run.as_ref().expect("a glide runs").shown(100);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].1, 1.0, "a glide shows full alpha");
        match &shown[0].0 {
            PaintItem::Border { widths, .. } => assert_eq!(widths, &[4.0; 4]),
            other => panic!("a border, got {other:?}"),
        }
    }

    /// A fade halfway from one fill to two layers shows the three layers at half alpha (M6-07).
    #[test]
    fn a_fade_halfway_shows_both_stacks_at_half_alpha() {
        let first = frame(None, vec![PaintItem::Fill(RED)], 0);
        let second = frame(Some(&first), vec![PaintItem::Fill(BLUE), border(1.0, WHITE)], 0);
        let shown = second.run.as_ref().expect("a fade runs").shown(100);
        let alphas: Vec<f32> = shown.iter().map(|(_, alpha)| *alpha).collect();
        assert_eq!(alphas, [0.5, 0.5, 0.5]);
        assert_eq!(shown[0].0, PaintItem::Fill(RED), "the layer shown before the change fades out");
    }

    /// A fade interrupted halfway goes back from the layers it shows, with their alphas (M6-07): the shown layers fade out
    /// at half of their alpha, and the new layer fades in.
    #[test]
    fn an_interrupted_fade_starts_from_the_layers_shown() {
        let first = frame(None, vec![PaintItem::Fill(RED)], 0);
        let second = frame(Some(&first), vec![PaintItem::Fill(BLUE), border(1.0, WHITE)], 0);
        let third = frame(Some(&second), vec![PaintItem::Fill(RED)], 100);
        let shown = third.run.as_ref().expect("the fade restarts").shown(200);
        let alphas: Vec<f32> = shown.iter().map(|(_, alpha)| *alpha).collect();
        assert_eq!(alphas, [0.25, 0.25, 0.25, 0.5]);
        assert_eq!(shown[3].0, PaintItem::Fill(RED));
    }

    /// Under Reduce Motion (#124) a change of a stack that would glide cross-fades instead, over the same duration.
    #[test]
    fn reduced_motion_cross_fades_a_stack_that_would_glide() {
        let first = stack_frame(None, vec![border(2.0, BLACK)], linear(), &[], 0, true);
        let second = stack_frame(Some(&first), vec![border(6.0, WHITE)], linear(), &[], 0, true);
        let run = second.run.as_ref().expect("a fade runs");
        assert_eq!(run.mode_name(), "fade");
        let alphas: Vec<f32> = run.shown(100).iter().map(|(_, alpha)| *alpha).collect();
        assert_eq!(alphas, [0.5, 0.5]);
    }

    /// A fill with its own motion in a stack that glides (M6-07c): `[Fill(red ~ Linear 100), Border(2px)] ~ Linear 400` to
    /// `[Fill(blue), Border(6px)]`. At 50 ms the fill is halfway on its own 100 ms and the border is 2.5px on the stack's
    /// 400 ms; at 100 ms the fill is blue and the border 3px. The running arguments are listed as `paint[0].color`, and
    /// `paint[1].width` (on the stack's motion).
    #[test]
    fn an_argument_glides_under_its_own_driver() {
        let stack = Some(Driver::Tween { duration_ms: 400, easing: Easing::Linear, delay_ms: 0 });
        let fill = Driver::Tween { duration_ms: 100, easing: Easing::Linear, delay_ms: 0 };
        let args: Vec<ArgDriver> = vec![(0, Rc::from("color"), fill)];
        let first = stack_frame(None, vec![PaintItem::Fill(RED), border(2.0, WHITE)], stack, &args, 0, false);
        let second = stack_frame(Some(&first), vec![PaintItem::Fill(BLUE), border(6.0, WHITE)], stack, &args, 0, false);
        let run = second.run.as_ref().expect("a glide runs");
        assert_eq!(run.mode_name(), "glide");

        let at_50 = run.shown(50);
        assert_eq!(at_50[0].0, PaintItem::Fill(mix(RED, BLUE, 0.5)), "the fill is halfway on its own motion");
        assert_eq!(at_50[1].0, border(2.5, WHITE), "the border is an eighth of the way on the stack's motion");
        let listed: Vec<String> = run.arg_animations(50).iter().map(|a| a.property.to_string()).collect();
        assert_eq!(listed, ["paint[0].color", "paint[1].width"], "the border's width runs on the stack's motion");

        let at_100 = run.shown(100);
        assert_eq!(at_100[0].0, PaintItem::Fill(BLUE), "the fill has arrived");
        assert_eq!(at_100[1].0, border(3.0, WHITE));
    }
}
