//! The motion of a shell (ADR 0067, ADR 0068, ADR 0077). What animates: the fields with a `~` motion (`$motion:` props,
//! ADR
//! 0077), the lifecycle blocks (`starting` and `exiting`) and the paint stacks. A field that animates goes from the
//! value it
//! shows to a new target on the frame clock of its surface. `Motion` keeps, per surface and per node identity (#112),
//! the
//! target of each animated field and the run towards it. `Motion::step` runs after `layout` and before `paint`: it
//! writes the
//! shown values into the computed values and the running animations into the node's `animations` (the scene's
//! `animations`).
//!
//! Colours are interpolated in OKLab, premultiplied by alpha (Björn Ottosson's matrices, sRGB transfer functions).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::look::{Look, Site};
use crate::paint::{self, EffectItem, PaintItem};
use crate::style::node_has_modifier;
use crate::style::{self, Computed, Easing, ModifierKind, State};
use crate::{Kind, Node};
use kachel_render::paint::ShaderValue;

/// The interval between the frames of an animation in a headless run, in ms of fake time (ADR 0067).
pub const FRAME_MS: i64 = 16;

/// An animated field of a node (ADR 0068): a colour, the opacity, or a length in logical pixels. The names are those of
/// `computed_json`, with the sides suffixed. The springs and tweens of the drivers run on any field (`Field::get` and
/// `Field::set` read and write the field of the computed values).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    Color,
    BarColor,
    PlaceholderColor,
    CursorColor,
    SelectionColor,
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
    Radius,
    BarWidth,
    TextSize,
    TranslateX,
    TranslateY,
    Scale,
    /// The `x` of a placed child (M6-02, #399).
    X,
    /// The `y` of a placed child.
    Y,
}

impl Field {
    /// Every field, the colours first (the order of the animations of a node).
    pub const ALL: [Field; 29] = [
        Field::Color,
        Field::BarColor,
        Field::PlaceholderColor,
        Field::CursorColor,
        Field::SelectionColor,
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
        Field::Radius,
        Field::BarWidth,
        Field::TextSize,
        Field::TranslateX,
        Field::TranslateY,
        Field::Scale,
        Field::X,
        Field::Y,
    ];

    /// The name of the field in the scene.
    pub fn name(self) -> &'static str {
        match self {
            Field::Color => "color",
            Field::BarColor => "bar_color",
            Field::PlaceholderColor => "placeholder_color",
            Field::CursorColor => "cursor_color",
            Field::SelectionColor => "selection_color",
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
            Field::Radius => "radius",
            Field::BarWidth => "bar_width",
            Field::TextSize => "text_size",
            Field::TranslateX => "translate_x",
            Field::TranslateY => "translate_y",
            Field::Scale => "scale",
            Field::X => "x",
            Field::Y => "y",
        }
    }

    /// Whether the field is a colour (its values are RGBA).
    pub fn is_color(self) -> bool {
        matches!(
            self,
            Field::Color | Field::BarColor | Field::PlaceholderColor | Field::CursorColor | Field::SelectionColor
        )
    }

    /// The value the field has in `c`. `None` for an optional length that is not set: such a field is never animated.
    fn get(self, c: &Computed) -> Option<Value> {
        Some(match self {
            Field::Color => Value::Color(c.color),
            Field::BarColor => return c.bar_color.map(Value::Color),
            Field::PlaceholderColor => return c.placeholder_color.map(Value::Color),
            Field::CursorColor => return c.cursor_color.map(Value::Color),
            Field::SelectionColor => return c.selection_color.map(Value::Color),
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
            Field::Radius => Value::Length(c.radius),
            Field::BarWidth => return c.bar_width.map(Value::Length),
            Field::TextSize => Value::Length(c.text_size),
            Field::TranslateX => Value::Length(c.translate[0]),
            Field::TranslateY => Value::Length(c.translate[1]),
            Field::Scale => Value::Length(c.scale),
            Field::X => Value::Length(c.offset[0]),
            Field::Y => Value::Length(c.offset[1]),
        })
    }

    /// Writes `value` into the field of `c`. The value has the kind of the field (a colour for a colour, else a
    /// length).
    fn set(self, c: &mut Computed, value: Value) {
        match (self, value) {
            (Field::Color, Value::Color(x)) => c.color = x,
            (Field::BarColor, Value::Color(x)) => c.bar_color = Some(x),
            (Field::PlaceholderColor, Value::Color(x)) => c.placeholder_color = Some(x),
            (Field::CursorColor, Value::Color(x)) => c.cursor_color = Some(x),
            (Field::SelectionColor, Value::Color(x)) => c.selection_color = Some(x),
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
            (Field::Radius, Value::Length(x)) => c.radius = x,
            (Field::BarWidth, Value::Length(x)) => c.bar_width = Some(x),
            (Field::TextSize, Value::Length(x)) => c.text_size = x,
            (Field::TranslateX, Value::Length(x)) => c.translate[0] = x,
            (Field::TranslateY, Value::Length(x)) => c.translate[1] = x,
            (Field::Scale, Value::Length(x)) => c.scale = x,
            (Field::X, Value::Length(x)) => c.offset[0] = x,
            (Field::Y, Value::Length(x)) => c.offset[1] = x,
            _ => unreachable!("`{}` is set with a value of its own kind", self.name()),
        }
    }
}

/// The value of an animated field: a colour, or a length (logical pixels; the opacity is a plain number from 0 to 1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    Color([u8; 4]),
    Length(f32),
    /// A float parameter of a shader (M7-07): a plain number, as the opacity is.
    Float(f32),
}

impl Value {
    /// The value as the scene shows it: `#rrggbbaa` for a colour, `12.5px` for a length, `0.5` for the opacity and `1`
    /// for
    /// the scale (plain numbers).
    pub fn text(self, field: Option<Field>) -> String {
        match self {
            Value::Color(color) => crate::style::hex(color),
            Value::Length(x) if matches!(field, Some(Field::Opacity | Field::Scale)) => x.to_string(),
            Value::Float(x) => x.to_string(),
            Value::Length(x) => format!("{x}px"),
        }
    }
}

/// A colour or length of a node that a driver or a lifecycle block runs on, as the scene shows it: the field, the
/// values it goes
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

/// The progress of an easing curve at the time fraction `t`: a cubic bezier from (0, 0) to (1, 1) with the control
/// points of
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
        _ => unreachable!("a run goes between values of one kind"),
    }
}

/// A tween along an easing curve: a `tween` driver, or a lifecycle run of one. It goes from `from` to `to` between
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

/// A spring (ADR 0068): an analytic damped oscillator of mass 1 whose distance to the target is its position. A value
/// has
/// one coordinate (a length) or four (a colour, premultiplied OKLab and alpha, ADR 0067); each coordinate is one spring
/// channel with the same parameters. The run starts from the position and velocity the value had when it was
/// retargeted.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Spring {
    /// The target in coordinates, and the position relative to it (`x0`) and the velocity (`v0`) at the start of the
    /// run.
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
        Value::Length(x) | Value::Float(x) => [f64::from(x), 0.0, 0.0, 0.0],
        Value::Color(c) => premultiplied(c),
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

    /// Settled (ADR 0068): every channel is within 0.01 px (0.0005 for an OKLab or alpha channel) of the target and
    /// slower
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

/// The run of the paint stack of a node as the scene shows it (M6-07): its mode (`glide` or `fade`), how far it is and
/// the
/// kind of its driver (`tween` or `spring`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PaintRun {
    pub(crate) mode: &'static str,
    pub(crate) progress: f64,
    pub(crate) kind: &'static str,
}

/// How a paint stack changes to its new target (M6-07): a glide goes layer by layer from the values shown, a fade shows
/// the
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
    /// The progress at `now`: the eased fraction of a tween, or `1 - x` of a spring. It is 0 until the delay has
    /// passed.
    fn progress(&self, now: i64) -> f64 {
        match self {
            Clock::Tween(t) => ease(t.easing, t.fraction(now)),
            Clock::Spring(s) => 1.0 - s.at(now).0[0],
        }
    }

    /// The progress the scene lists, as for every other animation (`Run::progress`): the linear fraction of the
    /// duration, rounded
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

/// Which stack a run belongs to (#174): the paint stack of a node, or its `effect`, which is a stack of at most one
/// shader
/// layer. Both run the same code; the effect differs only where `start_stack` says (a jump, not a cross-fade).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StackKind {
    Paint,
    Effect,
}

impl StackKind {
    /// The prop the stack is read from: `paint` or `effect`.
    fn prop(self) -> &'static str {
        match self {
            StackKind::Paint => "paint",
            StackKind::Effect => "effect",
        }
    }
}

/// A run of the paint stack of a node (M6-07, M6-07c): its mode, the clock of the stack's driver (none when only
/// arguments
/// glide), and the clock of each argument of a layer that glides under its own driver (`args`, layer, name, clock).
#[derive(Debug, Clone, PartialEq)]
struct StackRun {
    mode: StackMode,
    clock: Option<Clock>,
    args: Vec<(usize, String, Clock)>,
    /// Reduce Motion (#124) holds for this run: a shader's length jumps (M7-07, ADR 0079).
    reduced: bool,
    /// The stack is the `effect` of the node (#174): its arguments are animated as `effect.ARG`.
    kind: StackKind,
}

/// The driver of an argument of a paint layer (M6-07c): the layer, the argument's name and its driver.
type ArgDriver = (usize, String, Driver);

impl StackRun {
    /// The layers shown at `now`, each with its alpha. A glide shows the interpolated stack at full alpha; a fade shows
    /// the
    /// `from` layers at `a * (1 - p)` and the `to` layers at `p`, with `p` clamped to 0..=1. Layers of alpha 0 are left
    /// out.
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
        let own = self.args.iter().find(|(l, a, _)| *l == layer && a == arg).map(|(_, _, clock)| *clock);
        own.or(self.clock)
    }

    /// One layer of a glide at `now` (M6-07c): a fill's color and a border's width and color each have their own
    /// progress;
    /// the other layers have the stack's. The two sides have the same kind (`paint::same_shape`).
    fn glide_layer(&self, layer: usize, from: &PaintItem, to: &PaintItem, now: i64) -> PaintItem {
        let one = |arg: &str| {
            let p = self.arg_clock(layer, arg).map_or(1.0, |clock| clock.progress(now));
            paint::glide(std::slice::from_ref(from), std::slice::from_ref(to), p).remove(0)
        };
        match from {
            PaintItem::Fill(_) => one("color"),
            PaintItem::Shader { args, .. } => {
                let PaintItem::Shader { args: target, .. } = to else { unreachable!("a shader glides to a shader") };
                let values = args.iter().zip(target).map(|((name, a), (_, b))| {
                    let jumps = self.reduced && matches!(b, ShaderValue::Length(_));
                    let p =
                        if jumps { 1.0 } else { self.arg_clock(layer, name).map_or(1.0, |clock| clock.progress(now)) };
                    (name.clone(), paint::glide_value(a, b, p))
                });
                let PaintItem::Shader { file, shader, .. } = from else { unreachable!("matched above") };
                PaintItem::Shader { file: file.clone(), shader: shader.clone(), args: values.collect() }
            }
            PaintItem::Border { .. } => {
                let (PaintItem::Border { widths, .. }, PaintItem::Border { color, .. }) = (one("width"), one("color"))
                else {
                    unreachable!("a border glides to a border");
                };
                PaintItem::Border { widths, color }
            }
            // The slice of a picture glides like a length argument; under Reduce Motion it jumps (#175).
            PaintItem::Image { .. } if self.reduced => to.clone(),
            PaintItem::Image { .. } => one("slice"),
            _ => one(""),
        }
    }

    /// The clock the scene shows: the stack's, else the first argument's (a run has one of them).
    fn scene_clock(&self) -> Clock {
        self.clock.or_else(|| self.args.first().map(|(_, _, clock)| *clock)).expect("a run has a clock")
    }

    /// Whether every clock of the run has ended.
    fn done(&self, now: i64) -> bool {
        self.clock.is_none_or(|clock| clock.done(now)) && self.args.iter().all(|(_, _, clock)| clock.done(now))
    }

    fn mode_name(&self) -> &'static str {
        match self.mode {
            StackMode::Glide { .. } => "glide",
            StackMode::Fade { .. } => "fade",
        }
    }

    /// The animations of the arguments that glide (M6-07c): `paint[K].color` or `paint[K].width` of each layer whose
    /// value
    /// changes and whose clock runs (its own driver, else the stack's), from the value the layer has at the start of
    /// the
    /// glide to its target, with the progress and the kind of that clock.
    fn arg_animations(&self, now: i64) -> Vec<Animation> {
        let StackMode::Glide { from, to } = &self.mode else { return Vec::new() };
        let mut out = Vec::new();
        for (layer, (f, t)) in from.iter().zip(to).enumerate() {
            for arg in gliding_args(f) {
                let Some((from_value, to_value)) = arg_values(f, t, &arg) else { continue };
                // A length of a shader jumps under Reduce Motion (M7-07): no run is listed for it.
                if from_value == to_value || (self.reduced && matches!(from_value, Value::Length(_))) {
                    continue;
                }
                let Some(clock) = self.arg_clock(layer, &arg) else { continue };
                out.push(Animation {
                    field: None,
                    property: Cow::Owned(match self.kind {
                        StackKind::Paint => format!("paint[{layer}].{arg}"),
                        StackKind::Effect => format!("effect.{arg}"),
                    }),
                    from: from_value,
                    to: to_value,
                    progress: clock.scene_progress(now),
                    kind: clock.kind(),
                });
            }
        }
        out
    }

    /// The run with the drivers it has now (`stack_frame`): a fade needs the stack's driver, a glide keeps the stack's
    /// clock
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
fn gliding_args(item: &PaintItem) -> Vec<String> {
    let names = |list: &[&str]| list.iter().map(|name| name.to_string()).collect();
    match item {
        PaintItem::Fill(_) => names(&["color"]),
        PaintItem::Border { .. } => names(&["width", "color"]),
        // The slice of a picture glides (#175).
        PaintItem::Image { .. } => names(&["slice"]),
        // The float, length and color parameters glide; an int and a bool jump (ADR 0079).
        PaintItem::Shader { args, .. } => args
            .iter()
            .filter(|(_, value)| {
                matches!(value, ShaderValue::Float(_) | ShaderValue::Length(_) | ShaderValue::Color(_))
            })
            .map(|(name, _)| name.clone())
            .collect(),
        PaintItem::Gradient { .. } | PaintItem::Shadow { .. } => Vec::new(),
    }
}

/// The values of an argument of a layer that glides, from `from` to `to`: a fill's color, a border's color, or a
/// border's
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
        (PaintItem::Shader { args: a, .. }, PaintItem::Shader { args: b, .. }, _) => shader_arg_values(a, b, arg),
        (PaintItem::Image { slice: a, .. }, PaintItem::Image { slice: b, .. }, "slice") => {
            Some((Value::Length(*a), Value::Length(*b)))
        }
        _ => None,
    }
}

/// The values of a float, length or color parameter of two shader paints (M7-07). None for an int, a bool, or a name
/// that is not in both.
fn shader_arg_values(a: &[(String, ShaderValue)], b: &[(String, ShaderValue)], arg: &str) -> Option<(Value, Value)> {
    let find =
        |args: &[(String, ShaderValue)]| args.iter().find(|(name, _)| name == arg).map(|(_, value)| value.clone());
    match (find(a)?, find(b)?) {
        (ShaderValue::Float(x), ShaderValue::Float(y)) => Some((Value::Float(x), Value::Float(y))),
        (ShaderValue::Length(x), ShaderValue::Length(y)) => Some((Value::Length(x), Value::Length(y))),
        (ShaderValue::Color(c), ShaderValue::Color(d)) => Some((Value::Color(c), Value::Color(d))),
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

/// The stack of a node at `now` (M6-07). The first sight takes the target. A changed target starts a run under the
/// drivers
/// (`start_stack`); a run that is done is dropped; without a driver the stack jumps. A lifecycle run goes on while its
/// target
/// holds, whatever the driver (M6-08).
fn stack_frame(
    prev: Option<&StackProp>,
    target: Vec<PaintItem>,
    driver: Option<Driver>,
    args: &[ArgDriver],
    now: i64,
    reduced: bool,
    kind: StackKind,
) -> StackProp {
    let Some(prev) = prev else {
        return StackProp { target, run: None, lifecycle: false, exit: false };
    };
    let (run, lifecycle) = if prev.target != target {
        (start_stack(prev, &target, driver, args, now, reduced, kind), false)
    } else if prev.lifecycle {
        (prev.run.clone(), true)
    } else {
        (prev.run.clone().and_then(|run| run.kept(driver, args)), false)
    };
    let run = run.filter(|run| !run.done(now));
    StackProp { target, run, lifecycle, exit: false }
}

/// The stack of a node at `now` (M6-07, M6-08). A node seen for the first time whose `starting` block has a `paint`
/// entry runs
/// from the `starting` stack to its own; a node that returns from its ghost (`exit`) runs from what the ghost shows to
/// its own
/// stack under the `starting` driver. Otherwise `stack_frame`.
fn node_stack(
    prev: Option<&StackProp>,
    node: &Node,
    target: Vec<PaintItem>,
    args: &[ArgDriver],
    now: i64,
    reduced: bool,
    kind: StackKind,
) -> StackProp {
    let lifecycle = |from: &StackProp, block: ModifierKind| {
        let driver = Some(lifecycle_paint_driver(node, block, kind));
        let run = start_stack(from, &target, driver, args, now, reduced, kind).filter(|run| !run.done(now));
        StackProp { target: target.clone(), run, lifecycle: true, exit: false }
    };
    match prev {
        None if block_has_paint(node, ModifierKind::Starting, kind) => {
            let starting =
                block_stack(&node.data.look, State { starting: true, exiting: false, ..State::of(node) }, kind);
            let from = StackProp { target: starting, run: None, lifecycle: false, exit: false };
            lifecycle(&from, ModifierKind::Starting)
        }
        Some(prev) if prev.exit && prev.target != target => lifecycle(prev, ModifierKind::Starting),
        _ => stack_frame(prev, target, paint_driver(node, kind), args, now, reduced, kind),
    }
}

/// Whether a stack has a picture that is still being read (ADR 0091).
fn loads_picture(stack: &[PaintItem]) -> bool {
    stack.iter().any(|item| matches!(item, PaintItem::Image { state: kachel_image::State::Loading, .. }))
}

/// The stack of a node that waits for its picture (ADR 0091): the one of its `starting` block, else its own.
fn waiting_stack(node: &Node, own: Vec<PaintItem>, kind: StackKind) -> StackProp {
    let state = State { starting: true, exiting: false, ..State::of(node) };
    let starting = block_has_paint(node, ModifierKind::Starting, kind);
    let target = if starting { block_stack(&node.data.look, state, kind) } else { own };
    StackProp { target, run: None, lifecycle: false, exit: false }
}

/// Whether the block `kind` (`starting` or `exiting`) of a node has a `paint` entry (M6-08).
fn block_has_paint(node: &Node, block: ModifierKind, kind: StackKind) -> bool {
    node.data
        .look
        .blocks
        .iter()
        .any(|(block_kind, props)| *block_kind == block && props.iter().any(|(l, _)| *l == kind.prop()))
}

/// The stack of the look `look` in `state` (M6-08, #174): the paint stack, or the effect as a stack, of the effective
/// props
/// (`effective_props`, with the blocks that the state holds).
fn block_stack(look: &Look, state: State, kind: StackKind) -> Vec<PaintItem> {
    match kind {
        StackKind::Paint => paint::of_props(&style::effective_props(look, state)),
        StackKind::Effect => paint::effect_stack(&style::effective_props(look, state)),
    }
}

/// The driver of the paint stack of a lifecycle block `kind` (M6-08, ADR 0077): the block's own `paint` motion, else
/// the
/// node's `paint` driver, else `LIFECYCLE_DEFAULT`.
fn lifecycle_paint_driver(node: &Node, block: ModifierKind, stack: StackKind) -> Driver {
    node.data
        .look
        .motions
        .iter()
        .find_map(|(site, driver)| match site {
            Site::Modifier(k, name) if *k == block && *name == stack.prop() => Some(*driver),
            _ => None,
        })
        .or_else(|| paint_driver(node, stack))
        .unwrap_or(LIFECYCLE_DEFAULT)
}

/// The clock of a driver from `now` (M6-07): a spring (a tween of 0 to 1 under Reduce Motion, with an `ease`), or a
/// tween.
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

/// The run that a changed target starts (M6-07), from what is shown at `now`. The shown stack glides when it is one
/// plain
/// stack (no fade running) of the same shape as the target, and it is not Reduce Motion (#124); a glide runs under the
/// stack's driver and the drivers of its arguments, and needs one of them. Otherwise the shown layers cross-fade under
/// the
/// stack's driver (the arguments' drivers do not apply), and without a stack driver the change jumps.
fn start_stack(
    prev: &StackProp,
    target: &[PaintItem],
    driver: Option<Driver>,
    args: &[ArgDriver],
    now: i64,
    reduced: bool,
    kind: StackKind,
) -> Option<StackRun> {
    let stack_clock = driver.and_then(|drive| clock_of(drive, now, reduced));
    let shown: Vec<(PaintItem, f32)> = match &prev.run {
        Some(run) => run.shown(now),
        None => prev.target.iter().map(|item| (item.clone(), 1.0)).collect(),
    };
    let plain = prev.run.as_ref().is_none_or(|run| matches!(run.mode, StackMode::Glide { .. }));
    let items: Vec<PaintItem> = shown.iter().map(|(item, _)| item.clone()).collect();
    // Under Reduce Motion only a stack of shader paints glides (M7-07): its floats and colours glide, its lengths jump.
    // A picture is a shader's kind here: its slice is a length that jumps (#175).
    let shaders_only = target.iter().all(|item| matches!(item, PaintItem::Shader { .. } | PaintItem::Image { .. }));
    if plain && paint::same_shape(&items, target) && (!reduced || shaders_only) {
        let arg_clocks: Vec<(usize, String, Clock)> = args
            .iter()
            .filter_map(|(layer, arg, drive)| Some((*layer, arg.clone(), clock_of(*drive, now, reduced)?)))
            .collect();
        if stack_clock.is_none() && arg_clocks.is_empty() {
            return None;
        }
        return Some(StackRun {
            mode: StackMode::Glide { from: items, to: target.to_vec() },
            clock: stack_clock,
            args: arg_clocks,
            reduced,
            kind,
        });
    }
    // An effect is one shader layer: another file, another version or none on one side jumps, with no run (#174).
    if kind == StackKind::Effect {
        return None;
    }
    let clock = stack_clock?;
    Some(StackRun {
        mode: StackMode::Fade {
            from: shown.into_iter().filter(|(_, alpha)| *alpha > 0.0).collect(),
            to: target.to_vec(),
        },
        clock: Some(clock),
        args: Vec::new(),
        reduced: false,
        kind,
    })
}

/// The driver of the paint stack of a node (M6-07): the `paint` motion, overridden by the `paint` motion of a `hover`
/// or
/// `pressed` block that holds (as `field_drivers` does for the fields).
fn paint_driver(node: &Node, stack: StackKind) -> Option<Driver> {
    let all = &node.data.look.motions;
    let mut driver = all.iter().find_map(|(site, d)| match site {
        Site::Named(name) if *name == stack.prop() => Some(*d),
        _ => None,
    });
    for (kind, holds) in [
        (ModifierKind::Hover, node.hovered),
        (ModifierKind::Focused, node.focus_shown),
        (ModifierKind::Pressed, node.pressed),
    ] {
        if !holds {
            continue;
        }
        let block = all.iter().find_map(|(site, d)| match site {
            Site::Modifier(k, name) if *k == kind && *name == stack.prop() => Some(*d),
            _ => None,
        });
        if block.is_some() {
            driver = block;
        }
    }
    driver
}

/// The drivers of the argument of the effect of a node (#174): `effect.ARG` as the layer 0, a `hover` or `pressed`
/// block's
/// motion winning while it holds, as `paint_arg_drivers` does.
fn effect_arg_drivers(node: &Node) -> Vec<ArgDriver> {
    let all = &node.data.look.motions;
    let mut out: Vec<ArgDriver> = Vec::new();
    for (site, driver) in all {
        if let Site::EffectArg { arg, modifier: None } = site {
            out.push((0, arg.clone(), *driver));
        }
    }
    for (kind, holds) in [
        (ModifierKind::Hover, node.hovered),
        (ModifierKind::Focused, node.focus_shown),
        (ModifierKind::Pressed, node.pressed),
    ] {
        if !holds {
            continue;
        }
        for (site, driver) in all {
            if let Site::EffectArg { arg, modifier: Some(k) } = site {
                if *k == kind {
                    match out.iter_mut().find(|(_, a, _)| a == arg) {
                        Some(entry) => entry.2 = *driver,
                        None => out.push((0, arg.clone(), *driver)),
                    }
                }
            }
        }
    }
    out
}

/// The drivers of the arguments of the paint layers of a node (M6-07c): the `paint[K].ARG` motions, where a `hover` or
/// `pressed` block's motion for an argument wins while the block holds.
fn paint_arg_drivers(node: &Node) -> Vec<ArgDriver> {
    fn put(out: &mut Vec<ArgDriver>, layer: usize, arg: &str, driver: Driver) {
        match out.iter_mut().find(|(l, a, _)| *l == layer && a == arg) {
            Some(entry) => entry.2 = driver,
            None => out.push((layer, arg.to_string(), driver)),
        }
    }
    let all = &node.data.look.motions;
    let mut out: Vec<ArgDriver> = Vec::new();
    for (site, driver) in all {
        if let Site::PaintArg { layer, arg, modifier: None } = site {
            put(&mut out, *layer, arg, *driver);
        }
    }
    for (kind, holds) in [
        (ModifierKind::Hover, node.hovered),
        (ModifierKind::Focused, node.focus_shown),
        (ModifierKind::Pressed, node.pressed),
    ] {
        if !holds {
            continue;
        }
        for (site, driver) in all {
            if let Site::PaintArg { layer, arg, modifier: Some(k) } = site {
                if *k == kind {
                    put(&mut out, *layer, arg, *driver);
                }
            }
        }
    }
    out
}

/// The run of a field: a tween or a spring of a driver (ADR 0068). `Enter` and `Exit` are the runs of the `starting`
/// and
/// `exiting` values of a node (#112): a tween of a lifecycle block. `EnterSpring` and `ExitSpring` are the same runs
/// with a
/// spring of a lifecycle block's driver (M6-08).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Run {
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
            Run::Tween(t) | Run::Enter(t) | Run::Exit(t) => t.at(now),
            Run::Spring(s) | Run::EnterSpring(s) | Run::ExitSpring(s) => s.shown(now),
        }
    }

    fn done(&self, now: i64) -> bool {
        match self {
            Run::Tween(t) | Run::Enter(t) | Run::Exit(t) => now >= t.end(),
            Run::Spring(s) | Run::EnterSpring(s) | Run::ExitSpring(s) => s.settled(now),
        }
    }

    fn start_value(&self) -> Value {
        match self {
            Run::Tween(t) | Run::Enter(t) | Run::Exit(t) => t.from,
            Run::Spring(s) | Run::EnterSpring(s) | Run::ExitSpring(s) => s.from,
        }
    }

    fn target_value(&self) -> Value {
        match self {
            Run::Tween(t) | Run::Enter(t) | Run::Exit(t) => t.to,
            Run::Spring(s) | Run::EnterSpring(s) | Run::ExitSpring(s) => s.to,
        }
    }

    /// The fraction of the run done at `now`, rounded to 3 decimals: of the duration (a spring's is capped at 1).
    fn progress(&self, now: i64) -> f64 {
        let fraction = match self {
            Run::Tween(t) | Run::Enter(t) | Run::Exit(t) => t.fraction(now),
            Run::Spring(s) | Run::EnterSpring(s) | Run::ExitSpring(s) => {
                (s.elapsed_ms(now) as f64 / s.duration_ms as f64).min(1.0)
            }
        };
        (fraction * 1000.0).round() / 1000.0
    }

    fn kind(&self) -> &'static str {
        match self {
            Run::Tween(_) => "tween",
            Run::Spring(_) => "spring",
            Run::Enter(_) | Run::EnterSpring(_) => "starting",
            Run::Exit(_) | Run::ExitSpring(_) => "exiting",
        }
    }

    /// Whether the run is the one `drive` asks for: a tween or a spring for its driver, and nothing without one. A
    /// lifecycle run goes on while its target holds, whatever the driver (M6-08).
    fn driven_by(&self, drive: Option<Driver>) -> bool {
        matches!(
            (self, drive),
            (Run::Enter(_) | Run::Exit(_) | Run::EnterSpring(_) | Run::ExitSpring(_), _)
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

/// The runs of the drivers and lifecycle blocks of one surface, and its exits (#112, ADR 0069). The node identities are
/// those of
/// `Node::ident`. A node with an `exiting` modifier that is gone from a frame becomes a ghost in `ghosts`, which
/// `step` puts back into the tree until its glide is done. The leaving nodes are read from the last tree (`step`).
#[derive(Debug, Default)]
pub struct Motion {
    nodes: HashMap<Arc<str>, NodeProps>,
    /// The paint stacks.
    stacks: HashMap<Arc<str>, StackProp>,
    /// The `effect`s (#174), each a stack of its own.
    effects: HashMap<Arc<str>, StackProp>,
    ghosts: Vec<Ghost>,
    /// The nodes that show their `starting` values until their picture is there (ADR 0091), by identity.
    waiting: HashSet<String>,
    running: bool,
    /// A popup or a panel below the root of the surface has a run or leaves: its own surface shows it, so `running` is
    /// not set
    /// (#128).
    child_runs: bool,
    /// Reduce Motion (#124): the geometry jumps, and the colours and the opacity still run.
    reduced: bool,
}

/// The fade of a node that enters or leaves under Reduce Motion, in ms (#124): an `ease_out` of the opacity.
pub const REDUCED_FADE_MS: i64 = 150;

/// The driver of that fade (#124): an `ease_out` of `REDUCED_FADE_MS`, with no delay.
const REDUCED_FADE: Driver = Driver::Tween { duration_ms: REDUCED_FADE_MS, easing: Easing::Out, delay_ms: 0 };

/// Whether a field still animates under Reduce Motion (#124): the colours and the opacity do, every other field jumps.
fn moves_under_reduced(field: Field) -> bool {
    field.is_color() || field == Field::Opacity
}

/// Reduce Motion from the environment (#124): `KACHEL_REDUCED_MOTION=1` is on, any other value or none is off. A shell
/// or a
/// render reads it once when it starts, and gives it to its `Motion`s.
pub fn reduced_from_env() -> bool {
    std::env::var("KACHEL_REDUCED_MOTION").is_ok_and(|value| value == "1")
}

/// A node of a frame with an `exiting` modifier: its subtree as it was shown, its parent, the identities of its
/// previous
/// siblings (the nearest first) and the inherited values it was folded under.
#[derive(Debug, Clone)]
struct LastNode {
    node: Node,
    parent: Arc<str>,
    previous: Vec<Arc<str>>,
    inherit: style::Inherit,
}

/// A node that left (#112): a frozen copy of its subtree, whose root runs to the `exiting` values, and where it goes
/// back.
#[derive(Debug)]
struct Ghost {
    node: Node,
    parent: Arc<str>,
    previous: Vec<Arc<str>>,
    props: NodeProps,
    /// The paint stack of the ghost's root, from what it showed to the `exiting` stack (M6-08), if its `exiting` block
    /// has a
    /// `paint` entry.
    stack: Option<StackProp>,
    /// The effect stack of the ghost's root (#174), if its `exiting` block has an `effect` entry, and the margin it
    /// takes.
    effect: Option<StackProp>,
    effect_margin: f32,
}

/// The runs of a popup or a panel that leaves, copied from its ghost in the tree of its parent.
#[derive(Debug, Clone)]
pub(crate) struct LeavingRuns {
    props: NodeProps,
    stack: Option<StackProp>,
    effect: Option<StackProp>,
}

/// The state of one frame of a surface, which `visit` reads and writes.
struct Pass<'a> {
    /// The state of the frame before. `visit` takes the fields of a node out of `prev`.
    prev: HashMap<Arc<str>, NodeProps>,
    prev_stacks: &'a HashMap<Arc<str>, StackProp>,
    prev_effects: &'a HashMap<Arc<str>, StackProp>,
    prev_waiting: &'a HashSet<String>,
    next_waiting: HashSet<String>,
    now: i64,
    next: HashMap<Arc<str>, NodeProps>,
    next_stacks: HashMap<Arc<str>, StackProp>,
    next_effects: HashMap<Arc<str>, StackProp>,
    running: bool,
    child_runs: bool,
    reduced: bool,
}

impl Motion {
    /// The motion of a surface. `reduced` is Reduce Motion (#124), read once when the shell starts
    /// (`reduced_from_env`).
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

    /// Whether a run of the surface, or of a popup or a panel below its root, was still going after the last `step` or
    /// `advance`: another frame is due. `is_running` tells whether the surface itself has to be drawn in it.
    pub fn is_animating(&self) -> bool {
        self.running || self.child_runs
    }

    /// Whether a popup or a panel below the root has a run after the last `step` or `advance` (#128).
    pub(crate) fn has_child_runs(&self) -> bool {
        self.child_runs
    }

    /// Whether a ghost (a node that left) is still in the tree after the last `step` or `advance`.
    pub(crate) fn has_ghosts(&self) -> bool {
        !self.ghosts.is_empty()
    }

    /// The runs of the ghost whose element is `ident`, for the surface of a popup or a panel that leaves. None when it has
    /// no ghost of its own: a node above it leaves.
    pub(crate) fn leaving_runs(&self, ident: &str) -> Option<LeavingRuns> {
        let ghost = self.ghosts.iter().find(|ghost| &*element_root(&ghost.node).ident == ident)?;
        Some(LeavingRuns { props: ghost.props.clone(), stack: ghost.stack.clone(), effect: ghost.effect.clone() })
    }

    /// Takes the runs with which the root `ident` of this surface leaves. The ghost is in the tree of the parent, so without
    /// them a popup that returns while it leaves would jump to its values at rest (ADR 0077).
    pub(crate) fn leave(&mut self, ident: &str, runs: LeavingRuns) {
        let ident: Arc<str> = Arc::from(ident);
        self.nodes.insert(Arc::clone(&ident), runs.props);
        if let Some(stack) = runs.stack {
            self.stacks.insert(Arc::clone(&ident), stack);
        }
        if let Some(effect) = runs.effect {
            self.effects.insert(ident, effect);
        }
    }

    /// The number of ghosts in the tree after the last `step` or `advance` (#143).
    pub(crate) fn ghosts(&self) -> usize {
        self.ghosts.len()
    }

    /// Writes the values shown at `now_ms` into the folded values of `root`, which `layout` has set, and records the
    /// runs
    /// on each node. The fields of a `starting` or `exiting` block glide with the block's `~`, else the property's own
    /// motion, else `Ease(150ms)` (M6-08). A node seen for the first time takes its values without animating, unless
    /// its style has a `starting`
    /// modifier (its glide in); a node that is not in `root` any more is forgotten, unless it has an `exiting`
    /// modifier:
    /// then it stays as a ghost (#112). `last` is the tree of the frame before, as the last `step` left it (with
    /// its ghosts), `None` before the first frame; the nodes that leave are read from it. Returns whether a run is
    /// still going.
    pub fn step(&mut self, root: &mut Node, last: Option<&Node>, now_ms: i64) -> bool {
        // A ghost whose identity is back in the tree is dropped: the node starts from the values the ghost shows (ADR
        // 0069).
        if !self.ghosts.is_empty() {
            let mut idents = HashSet::new();
            identities(root, &mut idents);
            let (back, gone): (Vec<Ghost>, Vec<Ghost>) =
                std::mem::take(&mut self.ghosts).into_iter().partition(|ghost| idents.contains(&*ghost.node.ident));
            for ghost in back {
                // The runs are the element's, also when the ghost is the component that builds it.
                let ident = Arc::clone(&element_root(&ghost.node).ident);
                // The stack of the ghost goes back with it, so that `visit` sees it leave the ghost (M6-08).
                if let Some(effect) = ghost.effect {
                    self.effects.insert(Arc::clone(&ident), effect);
                }
                if let Some(stack) = ghost.stack {
                    self.stacks.insert(Arc::clone(&ident), stack);
                }
                self.nodes.insert(ident, ghost.props);
            }
            self.ghosts = gone;
        }
        let mut pass = Pass {
            next: HashMap::with_capacity(self.nodes.len()),
            next_stacks: HashMap::with_capacity(self.stacks.len()),
            next_effects: HashMap::with_capacity(self.effects.len()),
            prev: std::mem::take(&mut self.nodes),
            prev_stacks: &self.stacks,
            prev_effects: &self.effects,
            prev_waiting: &self.waiting,
            next_waiting: HashSet::new(),
            now: now_ms,
            running: false,
            child_runs: false,
            reduced: self.reduced,
        };
        visit(&mut pass, root, None, style::Inherit::default(), true);
        let Pass { next, next_stacks, next_effects, next_waiting, mut running, mut child_runs, .. } = pass;
        // The nodes of the last tree that are gone now, whose parent is still there, become ghosts (in tree order).
        let mut left = Vec::new();
        if let Some(last) = last {
            leaving(last, true, style::Inherit::default(), &next, &mut left);
        }
        for last in left {
            let key = Arc::clone(&element_root(&last.node).ident);
            let last_effect = self.effects.get(&key);
            if let Some(ghost) = ghost_of(last, now_ms, self.reduced, self.stacks.get(&key), last_effect) {
                self.ghosts.push(ghost);
            }
        }
        // A ghost whose parent is gone is dropped; the others go on, and are put back into the tree.
        let mut ghosts = Vec::new();
        for mut ghost in std::mem::take(&mut self.ghosts) {
            if next.contains_key(&*ghost.parent) && advance_ghost(&mut ghost, now_ms) {
                ghosts.push(ghost);
            }
        }
        for ghost in &ghosts {
            insert_ghost(root, ghost);
        }
        for ghost in &ghosts {
            if element_root(&ghost.node).data.kind.is_own_surface() {
                child_runs = true;
            } else {
                running = true;
            }
        }
        self.nodes = next;
        self.stacks = next_stacks;
        self.effects = next_effects;
        self.waiting = next_waiting;
        self.ghosts = ghosts;
        self.running = running;
        self.child_runs = child_runs;
        running
    }

    /// Moves the runs of the surface to `now_ms` in place (ADR 0078), when nothing but time has changed since the last
    /// `step` or `advance`: no style is folded, no node is copied and no run starts. The result is the tree that `step`
    /// would give. Returns whether a ghost was taken out: the indices of its siblings have changed then.
    pub(crate) fn advance(&mut self, root: &mut Node, now_ms: i64) -> bool {
        let mut walk = Walk {
            nodes: &mut self.nodes,
            stacks: &mut self.stacks,
            effects: &mut self.effects,
            ghosts: &mut self.ghosts,
            now: now_ms,
            running: false,
            child_runs: false,
            ghost_left: false,
        };
        walk.node(root, None, true);
        let Walk { running, child_runs, ghost_left, .. } = walk;
        self.running = running;
        self.child_runs = child_runs;
        ghost_left
    }
}

/// The state of one `Motion::advance` walk: the runs of the surface, moved to `now`, and what the walk finds.
struct Walk<'a> {
    nodes: &'a mut HashMap<Arc<str>, NodeProps>,
    stacks: &'a mut HashMap<Arc<str>, StackProp>,
    effects: &'a mut HashMap<Arc<str>, StackProp>,
    ghosts: &'a mut Vec<Ghost>,
    now: i64,
    running: bool,
    child_runs: bool,
    /// A ghost was taken out of the tree in this walk.
    ghost_left: bool,
}

impl Walk<'_> {
    /// One node of the tree, with its children (`Motion::advance`). `parent_color` is the shown colour of the parent
    /// when it changed in this walk, else None. A popup or a panel that is not the root is not walked below: its runs
    /// are its own surface's (#128), and it only counts for `child_runs`.
    fn node(&mut self, node: &mut Node, parent_color: Option<[u8; 4]>, is_root: bool) {
        let ident = Arc::clone(&node.ident);
        let own_surface = node.data.kind.is_own_surface() && !is_root;
        let color_before = node.folded.as_ref().map(|folded| folded.computed.color);
        // An inherited colour is the parent's shown colour (`visit`): it runs nothing of its own.
        if let Some(folded) = node.folded.as_mut() {
            if let (Some(color), true) = (parent_color, folded.inherited.contains(&"color")) {
                folded.computed.color = color;
                let color_prop =
                    self.nodes.get_mut(&*ident).and_then(|props| props.iter_mut().find(|(f, _)| *f == Field::Color));
                if let Some((_, prop)) = color_prop {
                    prop.target = Value::Color(color);
                }
            }
        }
        if node.moving {
            let mut animations = Vec::new();
            if let (Some(props), Some(folded)) = (self.nodes.get_mut(&*ident), node.folded.as_mut()) {
                for (field, prop) in props.iter_mut() {
                    show_prop(prop, *field, &mut folded.computed, self.now, &mut animations);
                }
            }
            if let Some(stack) = self.stacks.get_mut(&*ident) {
                if stack.run.as_ref().is_some_and(|run| run.done(self.now)) {
                    stack.run = None;
                }
                match &stack.run {
                    Some(run) => {
                        show_run(node, run, self.now);
                        animations.extend(run.arg_animations(self.now));
                    }
                    None => {
                        node.paint_shown = None;
                        node.paint_run = None;
                    }
                }
            }
            if let Some(stack) = self.effects.get_mut(&*ident) {
                if stack.run.as_ref().is_some_and(|run| run.done(self.now)) {
                    stack.run = None;
                }
                match &stack.run {
                    Some(run) => {
                        node.effect_shown = effect_shown(run, self.now, node_effect_margin(node));
                        animations.extend(run.arg_animations(self.now));
                    }
                    None => node.effect_shown = None,
                }
            }
            node.animations = animations;
            let props_run = self.nodes.get(&*ident).is_some_and(|props| props.iter().any(|(_, p)| p.run.is_some()));
            let stack_run = self.stacks.get(&*ident).is_some_and(|stack| stack.run.is_some());
            let effect_run = self.effects.get(&*ident).is_some_and(|stack| stack.run.is_some());
            node.moving = props_run || stack_run || effect_run;
        }
        if own_surface {
            self.child_runs |= node.moving;
            return;
        }
        self.running |= node.moving;
        // The colour the children inherit: the new shown one when this walk changed it, else none (they keep theirs).
        let child_color = match (&node.folded, color_before) {
            (Some(folded), Some(before)) if folded.computed.color != before => Some(folded.computed.color),
            (Some(_), _) => None,
            (None, _) => parent_color,
        };
        let mut index = 0;
        while index < node.children.len() {
            if node.children[index].exiting {
                if self.ghost(&mut node.children[index]) {
                    index += 1;
                } else {
                    node.children.remove(index);
                }
            } else {
                self.node(&mut node.children[index], child_color, false);
                index += 1;
            }
        }
    }

    /// Moves the ghost of a child that is leaving (`exiting`) and copies its shown values into the child. Returns false
    /// when the ghost is gone: the child is then taken out of the tree. A child without a ghost entry is left as it is.
    fn ghost(&mut self, child: &mut Node) -> bool {
        let Some(position) = self.ghosts.iter().position(|ghost| ghost.node.ident == child.ident) else {
            return true;
        };
        let ghost = &mut self.ghosts[position];
        if !advance_ghost(ghost, self.now) {
            self.ghosts.remove(position);
            self.ghost_left = true;
            return false;
        }
        let root = element_root(&ghost.node);
        let (folded, animations) = (root.folded.clone(), root.animations.clone());
        let (paint_shown, paint_run) = (root.paint_shown.clone(), root.paint_run.clone());
        let effect_shown = root.effect_shown.clone();
        let shown = element_root_mut(child);
        shown.folded = folded;
        shown.animations = animations;
        shown.paint_shown = paint_shown;
        shown.paint_run = paint_run;
        shown.effect_shown = effect_shown;
        if shown.data.kind.is_own_surface() {
            self.child_runs = true;
        } else {
            self.running = true;
        }
        true
    }
}

/// Moves one field of a node to `now` (`Motion::advance`): a run that is done is dropped and the field takes its
/// target; a run still going sets the field to the value it shows, and lists its animation in `out` as `animate` does.
/// A field
/// without a run is left as it is.
fn show_prop(prop: &mut Prop, field: Field, computed: &mut Computed, now: i64, out: &mut Vec<Animation>) {
    let Some(run) = prop.run else {
        return;
    };
    if run.done(now) {
        prop.run = None;
        field.set(computed, prop.target);
        return;
    }
    field.set(computed, run.shown(now));
    out.push(Animation {
        field: Some(field),
        property: Cow::Borrowed(field.name()),
        from: run.start_value(),
        to: run.target_value(),
        progress: run.progress(now),
        kind: run.kind(),
    });
}

/// The identities of the nodes of `node` and below.
fn identities(node: &Node, out: &mut HashSet<String>) {
    out.insert(node.ident.to_string());
    for child in &node.children {
        identities(child, out);
    }
}

/// The nodes of the last tree that are gone from this frame and have an `exiting` block, while their parent is
/// still there (#112). `node` is a node of the last tree and `next` holds the identities of this frame; `inherit` is
/// what
/// `node` is folded under. The nodes are found in tree order. A ghost has none, nor does a popup or a panel that is not
/// the
/// root: its content is its own surface's.
fn leaving(
    node: &Node,
    is_root: bool,
    inherit: style::Inherit,
    next: &HashMap<Arc<str>, NodeProps>,
    out: &mut Vec<LastNode>,
) {
    if node.exiting || (node.data.kind.is_own_surface() && !is_root) {
        return;
    }
    let child_inherit = node.folded.as_ref().map_or(inherit, |folded| folded.inherit);
    for (at, child) in node.children.iter().enumerate() {
        if child.exiting {
            continue;
        }
        let gone = next.contains_key(&*node.ident) && !next.contains_key(&*child.ident);
        if gone && node_has_modifier(element_root(child), Some(ModifierKind::Exiting)) {
            let mut leaving = child.clone();
            clear_surface_content(&mut leaving);
            out.push(LastNode {
                node: leaving,
                parent: Arc::clone(&node.ident),
                previous: node.children[..at].iter().rev().map(|before| Arc::clone(&before.ident)).collect(),
                inherit: child_inherit,
            });
        }
        leaving(child, false, child_inherit, next, out);
    }
}

/// The ghost of a node that left (#112): its subtree, frozen as it was shown, and the runs of its root from the values
/// it
/// showed to its `exiting` values. A field of the `exiting` block glides with its driver; a field without one jumps. A
/// node
/// with no field to glide has no ghost (it is gone at once).
fn ghost_of(
    last: LastNode,
    now: i64,
    reduced: bool,
    last_stack: Option<&StackProp>,
    last_effect: Option<&StackProp>,
) -> Option<Ghost> {
    let state = State { hovered: false, focused: false, pressed: false, starting: false, exiting: true };
    // A component has no style: the element its body builds is the one that glides out (a component's `if` branch).
    let exiting = style::of_state(element_root(&last.node), last.inherit, state)?;
    // The opacity of the node in its normal state: an `exiting` style that does not change it leaves it to the fade
    // below.
    let normal = State { starting: false, exiting: false, ..State::of(&last.node) };
    let normal_opacity =
        style::of_state(element_root(&last.node), last.inherit, normal).and_then(|f| Field::Opacity.get(&f.computed));
    // The `exiting` driver of every field (M6-08), computed before the node is moved. A ghost is only recorded for a
    // node
    // with an `exiting` block (`visit`).
    let base = field_drivers(element_root(&last.node));
    let exit_drivers: Vec<(Field, Driver)> = Field::ALL
        .iter()
        .map(|&f| (f, lifecycle_driver(element_root(&last.node), ModifierKind::Exiting, f, &base)))
        .collect();
    // A lifecycle block's paint (M6-08): the stack runs from what the node showed to the `exiting` stack, under the
    // `exiting`
    // driver. Computed before the node is moved.
    let stack = block_has_paint(element_root(&last.node), ModifierKind::Exiting, StackKind::Paint).then(|| {
        let root = element_root(&last.node);
        let target = block_stack(
            &root.data.look,
            State { hovered: false, focused: false, pressed: false, starting: false, exiting: true },
            StackKind::Paint,
        );
        let from = last_stack.cloned().unwrap_or_else(|| StackProp {
            target: crate::paint_of(root).into_owned(),
            run: None,
            lifecycle: false,
            exit: false,
        });
        let driver = Some(lifecycle_paint_driver(root, ModifierKind::Exiting, StackKind::Paint));
        let run = start_stack(&from, &target, driver, &paint_arg_drivers(root), now, reduced, StackKind::Paint)
            .filter(|run| !run.done(now));
        StackProp { target, run, lifecycle: true, exit: true }
    });
    // The `exiting` effect (#174) runs as the paint stack does: from the effect the node showed, under its `exiting`
    // driver.
    let exiting_state = State { hovered: false, focused: false, pressed: false, starting: false, exiting: true };
    let effect_margin =
        paint::effect_margin(&style::effective_props(&element_root(&last.node).data.look, exiting_state));
    let effect = block_has_paint(element_root(&last.node), ModifierKind::Exiting, StackKind::Effect).then(|| {
        let root = element_root(&last.node);
        let target = block_stack(&root.data.look, exiting_state, StackKind::Effect);
        let from = last_effect.cloned().unwrap_or_else(|| StackProp {
            target: paint::effect_stack(&style::effective_props(&root.data.look, normal)),
            run: None,
            lifecycle: false,
            exit: false,
        });
        let driver = Some(lifecycle_paint_driver(root, ModifierKind::Exiting, StackKind::Effect));
        let run = start_stack(&from, &target, driver, &effect_arg_drivers(root), now, reduced, StackKind::Effect)
            .filter(|run| !run.done(now));
        StackProp { target, run, lifecycle: true, exit: true }
    });
    let mut node = last.node;
    let folded = element_root_mut(&mut node).folded.as_mut()?;
    let mut props: NodeProps = Vec::new();
    // Reduce Motion (#124): a change of geometry is left out, and the opacity fades out instead (from its shown value
    // to 0),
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
        let driver = exit_drivers.iter().find(|(f, _)| *f == field).map_or(LIFECYCLE_DEFAULT, |(_, d)| *d);
        match lifecycle_run(from, to, driver, now, field, true) {
            Some(run) => props.push((field, Prop { target: to, run: Some(run) })),
            None => field.set(&mut folded.computed, to),
        }
    }
    if let (true, false, Some(from)) = (geometry_changes, sets_opacity, shown_opacity) {
        let to = Value::Length(0.0);
        let run = lifecycle_run(from, to, REDUCED_FADE, now, Field::Opacity, true);
        props.push((Field::Opacity, Prop { target: to, run }));
    }
    if props.is_empty() && stack.is_none() && effect.is_none() {
        return None;
    }
    node.hovered = false;
    node.pressed = false;
    node.exiting = true;
    node.animations = Vec::new();
    // A ghost does not run its paint stack any more: it shows the stack it is built with (M6-07). A ghost with an
    // `exiting`
    // paint entry shows its stack instead (M6-08, in `advance`).
    node.paint_shown = None;
    node.paint_run = None;
    element_root_mut(&mut node).effect_shown = None;
    Some(Ghost { node, parent: last.parent, previous: last.previous, props, stack, effect, effect_margin })
}

/// The element a node paints as: the node itself, or for a component (which has no style) the element its body builds.
fn element_root(node: &Node) -> &Node {
    match (&node.data.kind, node.children.first()) {
        (Kind::Component { .. }, Some(child)) => element_root(child),
        _ => node,
    }
}

/// `element_root`, mutable.
fn element_root_mut(node: &mut Node) -> &mut Node {
    if matches!(node.data.kind, Kind::Component { .. }) && !node.children.is_empty() {
        return element_root_mut(&mut node.children[0]);
    }
    node
}

/// Moves the runs of a ghost to `now` and writes the values they show into its root (#112). Returns whether a run is
/// left.
fn advance_ghost(ghost: &mut Ghost, now: i64) -> bool {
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
    // The effect of the ghost (#174): the arguments of its run, else the `exiting` effect it holds.
    let mut effect_running = false;
    if let Some(effect) = ghost.effect.as_mut() {
        if effect.run.as_ref().is_some_and(|run| run.done(now)) {
            effect.run = None;
        }
        match &effect.run {
            Some(run) => {
                root.effect_shown = effect_shown(run, now, ghost.effect_margin);
                root.animations.extend(run.arg_animations(now));
                effect_running = true;
            }
            None => {
                root.effect_shown = effect.target.iter().find_map(|item| match item {
                    PaintItem::Shader { file, shader, args } => Some(EffectItem {
                        file: file.clone(),
                        shader: shader.clone(),
                        args: args.clone(),
                        margin: ghost.effect_margin,
                    }),
                    _ => None,
                });
            }
        }
    }
    stack_running || effect_running || ghost.props.iter().any(|(_, prop)| prop.run.is_some())
}

/// Puts a copy of a ghost back into the tree where it was: after the nearest of its previous siblings that is still
/// there,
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

/// The driver of each field of a node that applies now: the drivers of its props (ADR 0068). The first driver of a
/// field wins. A modifier block that holds wins for its fields (M6-07): while
/// the node is hovered, the `hover` drivers replace the base ones of their fields, and while it is pressed the
/// `pressed`
/// ones replace those in turn. So entering runs the block's motion and leaving runs the base motion.
fn field_drivers(node: &Node) -> Vec<(Field, Driver)> {
    let all = &node.data.look.motions;
    let mut out: Vec<(Field, Driver)> = Vec::new();
    for (site, driver) in all {
        let fields: Vec<Field> = match site {
            Site::Named(name) => prop_fields(name),
            Site::Modifier(..) | Site::PaintArg { .. } | Site::EffectArg { .. } => continue,
        };
        for field in fields {
            if !out.iter().any(|(f, _)| *f == field) {
                out.push((field, *driver));
            }
        }
    }
    for (kind, holds) in [
        (ModifierKind::Hover, node.hovered),
        (ModifierKind::Focused, node.focus_shown),
        (ModifierKind::Pressed, node.pressed),
    ] {
        if !holds {
            continue;
        }
        let mut block: Vec<(Field, Driver)> = Vec::new();
        for (site, driver) in all {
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
    Field::ALL.into_iter().find(|field| field.name() == name)
}

/// Whether the fields of a node that was there in the frame before are at rest (#286): no run in `previous`, and the style
/// asks for the values it has. `visit` would then give `previous` again. An inherited colour is the parent's shown one.
fn at_rest(previous: &NodeProps, computed: &Computed, parent_color: Option<[u8; 4]>, inherits_color: bool) -> bool {
    let mut kept = previous.iter();
    for field in Field::ALL {
        let Some(mut value) = field.get(computed) else { continue };
        if let (true, Field::Color, Some(color)) = (inherits_color, field, parent_color) {
            value = Value::Color(color);
        }
        match kept.next() {
            Some((f, prop)) if *f == field && prop.run.is_none() && prop.target == value => {}
            _ => return false,
        }
    }
    kept.next().is_none()
}

/// One node of a frame and its children (see `Motion::step`): the runs of its fields are recorded in `pass`, and the
/// node is
/// kept as an exit when it has an `exiting` modifier (#112).
///
/// A node with a `starting` or `exiting` block runs its lifecycle fields with the block's motion, else the property's
/// own,
/// else `LIFECYCLE_DEFAULT` (M6-08).
///
/// The content of a popup or a panel is not visited with the surface that holds it: it is a surface of its own, with
/// its own
/// motion, which knows its pointer (#125). Only its root is, so that it can leave as a ghost. `is_root` is true for the
/// root
/// of the surface that is stepped.
fn visit(
    pass: &mut Pass<'_>,
    node: &mut Node,
    parent_color: Option<[u8; 4]>,
    parent_inherit: style::Inherit,
    is_root: bool,
) {
    let now = pass.now;
    let ident = Arc::clone(&node.ident);
    // A node that waited for its picture is seen as if for the first time, until its `starting` glide begins (ADR 0091).
    let previous = pass.prev.remove(&*ident).filter(|_| !pass.prev_waiting.contains(&*ident));
    let first_sight = previous.is_none();
    let previous: NodeProps = previous.unwrap_or_default();
    let drives = field_drivers(node);
    // The content of a popup or a panel that is not the root is drawn by its own surface (#128).
    let own_surface = node.data.kind.is_own_surface() && !is_root;
    // The values a node glides in from (#112): its style folded in the `starting` state, on its first frame only.
    let from_values: Option<Computed> = if first_sight && node_has_modifier(node, Some(ModifierKind::Starting)) {
        let state = State { starting: true, exiting: false, ..State::of(node) };
        style::of_state(node, parent_inherit, state).map(|folded| folded.computed)
    } else {
        None
    };
    let waits = from_values.is_some() && loads_picture(&crate::paint_of(node));
    let mut animations = Vec::new();
    let mut props: NodeProps = Vec::new();
    let mut child_color = parent_color;
    let mut child_inherit = parent_inherit;
    let reduced = pass.reduced;
    // The paint stack of the node (M6-07): its target, which is what `paint_of` draws, and its run.
    let arg_drivers = paint_arg_drivers(node);
    let stack = node.folded.is_some().then(|| {
        let target = crate::paint_of(node).into_owned();
        if waits {
            return waiting_stack(node, target, StackKind::Paint);
        }
        let prev = pass.prev_stacks.get(&*ident).filter(|_| !first_sight);
        node_stack(prev, node, target, &arg_drivers, now, reduced, StackKind::Paint)
    });
    // The `effect` of the node (#174) is a stack of its own, kept apart from the paint's.
    let effect_args = effect_arg_drivers(node);
    let effect = node.folded.is_some().then(|| {
        let state = State::of(node);
        let target = paint::effect_stack(&style::effective_props(&node.data.look, state));
        if waits {
            return waiting_stack(node, target, StackKind::Effect);
        }
        let prev = pass.prev_effects.get(&*ident).filter(|_| !first_sight);
        node_stack(prev, node, target, &effect_args, now, reduced, StackKind::Effect)
    });
    node.paint_shown = None;
    node.paint_run = None;
    node.effect_shown = None;
    node.waiting = waits;
    if waits {
        pass.next_waiting.insert(ident.to_string());
        if let Some(stack) = stack.as_ref().filter(|_| block_has_paint(node, ModifierKind::Starting, StackKind::Paint))
        {
            node.paint_shown = Some(stack.target.iter().map(|item| (item.clone(), 1.0)).collect());
        }
        if block_has_paint(node, ModifierKind::Starting, StackKind::Effect) {
            let state = State { starting: true, exiting: false, ..State::of(node) };
            node.effect_shown = paint::effect_item(&style::effective_props(&node.data.look, state)).cloned();
        }
    }
    // A lifecycle block (M6-08): its `starting` drivers of every field, which its entering and returning runs use.
    let blocks =
        node.data.look.blocks.iter().any(|(kind, _)| matches!(kind, ModifierKind::Starting | ModifierKind::Exiting));
    let starting_drives: Vec<(Field, Driver)> = if blocks {
        Field::ALL.iter().map(|&f| (f, lifecycle_driver(node, ModifierKind::Starting, f, &drives))).collect()
    } else {
        Vec::new()
    };
    let inherits_color = node.folded.as_ref().is_some_and(|folded| folded.inherited.contains(&"color"));
    let rests =
        node.folded.as_ref().is_some_and(|folded| at_rest(&previous, &folded.computed, parent_color, inherits_color));
    if let (true, Some(folded)) = (rests, node.folded.as_mut()) {
        // Nothing of the node changed and nothing runs, as for most nodes of most frames: its state is kept as it is.
        if let (true, Some(color)) = (inherits_color, parent_color) {
            folded.computed.color = color;
        }
        child_color = Some(folded.computed.color);
        child_inherit = folded.inherit;
        props = previous;
    } else if let Some(folded) = node.folded.as_mut() {
        let c: &mut Computed = &mut folded.computed;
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
        props.reserve_exact(Field::ALL.len());
        for (field, fresh) in fresh {
            let Some(fresh) = fresh else { continue };
            let inherited = inherits_color && field == Field::Color;
            let prop = if inherited {
                // An inherited colour is the parent's shown colour and runs nothing of its own.
                let own = match fresh {
                    Value::Color(own) => own,
                    Value::Length(_) | Value::Float(_) => unreachable!("the text colour is a colour"),
                };
                Prop { target: Value::Color(parent_color.unwrap_or(own)), run: None }
            } else if waits {
                // The values its glide will start from, held until the picture is there.
                let held = match from_values.as_ref().and_then(|values| field.get(values)) {
                    _ if fades_in && field == Field::Opacity => Value::Length(0.0),
                    Some(from) if !reduced || moves_under_reduced(field) => from,
                    _ => fresh,
                };
                Prop { target: held, run: None }
            } else if reduced && !moves_under_reduced(field) {
                // Reduce Motion (#124): the field shows its target at once, and no run starts on it.
                Prop { target: fresh, run: None }
            } else {
                let before = previous.iter().find(|(f, _)| *f == field).map(|(_, p)| *p);
                let drive = drives.iter().find(|(f, _)| *f == field).map(|(_, d)| *d);
                let entering = from_values.as_ref().and_then(|values| field.get(values)).filter(|from| *from != fresh);
                let starting = starting_drives.iter().find(|(f, _)| *f == field).map_or(LIFECYCLE_DEFAULT, |(_, d)| *d);
                match (before, entering) {
                    (None, _) if fades_in && field == Field::Opacity && drive.is_none() => {
                        match lifecycle_run(Value::Length(0.0), fresh, REDUCED_FADE, now, field, false) {
                            Some(run) => begin(run, now, field, &mut animations),
                            None => Prop { target: fresh, run: None },
                        }
                    }
                    (None, Some(from)) => match lifecycle_run(from, fresh, starting, now, field, false) {
                        Some(run) => begin(run, now, field, &mut animations),
                        None => Prop { target: fresh, run: None },
                    },
                    // A node that returns while its ghost runs glides from what the ghost shows (M6-08, ADR 0077).
                    (Some(b), _) if b.target != fresh && matches!(b.run, Some(Run::Exit(_) | Run::ExitSpring(_))) => {
                        match lifecycle_run(b.shown(now), fresh, starting, now, field, false) {
                            Some(run) => begin(run, now, field, &mut animations),
                            None => Prop { target: fresh, run: None },
                        }
                    }
                    _ => animate(before, fresh, drive, now, field, &mut animations),
                }
            };
            if prop.run.is_some() || inherited || waits {
                field.set(c, prop.shown(now));
            }
            props.push((field, prop));
        }
        // The runs of a popup or a panel that is not the root are the run of its own surface (#128): they do not make
        // the
        // surface that holds it running, so that it is not presented again while only the popup moves.
        if !own_surface && props.iter().any(|(_, p)| p.run.is_some()) {
            pass.running = true;
        }
        child_color = Some(c.color);
        child_inherit = folded.inherit;
    }
    // A run of the node (its fields or its paint stack), which `Motion::advance` looks at (`moving`).
    let moving = props.iter().any(|(_, p)| p.run.is_some())
        || stack.as_ref().is_some_and(|stack| stack.run.is_some())
        || effect.as_ref().is_some_and(|stack| stack.run.is_some());
    if let Some(stack) = stack {
        if !own_surface && stack.run.is_some() {
            pass.running = true;
        }
        if let Some(run) = &stack.run {
            show_run(node, run, now);
            animations.extend(run.arg_animations(now));
        }
        pass.next_stacks.insert(Arc::clone(&ident), stack);
    }
    if let Some(stack) = effect {
        if !own_surface && stack.run.is_some() {
            pass.running = true;
        }
        if let Some(run) = &stack.run {
            node.effect_shown = effect_shown(run, now, node_effect_margin(node));
            animations.extend(run.arg_animations(now));
        }
        pass.next_effects.insert(Arc::clone(&ident), stack);
    }
    node.animations = animations;
    node.moving = moving;
    if own_surface {
        pass.child_runs |= moving;
        pass.next.insert(ident, props);
        return;
    }
    for child in node.children.iter_mut() {
        visit(pass, child, child_color, child_inherit, false);
    }
    pass.next.insert(ident, props);
}

/// The effect a run shows at `now` (#174): its one shader layer, with the margin of the node's effective effect (a
/// jump, as it
/// is the target's). None when the run shows no layer.
fn effect_shown(run: &StackRun, now: i64, margin: f32) -> Option<EffectItem> {
    let (PaintItem::Shader { file, shader, args }, _) = run.shown(now).into_iter().next()? else { return None };
    Some(EffectItem { file, shader, args, margin })
}

/// The margin of the effect a node's state holds (#174), 0 when it has none.
fn node_effect_margin(node: &Node) -> f32 {
    let state = State::of(node);
    paint::effect_margin(&style::effective_props(&node.data.look, state))
}

/// Shows the layers of a stack run at `now` on `node`: its `paint_shown` and its `paint_run` (M6-07).
fn show_run(node: &mut Node, run: &StackRun, now: i64) {
    node.paint_shown = Some(run.shown(now));
    let clock = run.scene_clock();
    node.paint_run = Some(PaintRun { mode: run.mode_name(), progress: clock.scene_progress(now), kind: clock.kind() });
}

/// Clears the children of the popups and panels in `node`, `node` itself included (#128). Their content is the last
/// frame of
/// their own surface, which a leaving one shows (`animate_child`): the copy of a leaving node does not need it.
fn clear_surface_content(node: &mut Node) {
    if node.data.kind.is_own_surface() {
        node.children.clear();
        return;
    }
    for child in &mut node.children {
        clear_surface_content(child);
    }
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

/// The driver of a field in a lifecycle run (M6-08, ADR 0077): the first `~` of the block `kind` (`starting` or
/// `exiting`)
/// for the field, else the node's own driver of it (`base`), else `LIFECYCLE_DEFAULT`.
fn lifecycle_driver(node: &Node, kind: ModifierKind, field: Field, base: &[(Field, Driver)]) -> Driver {
    node.data
        .look
        .motions
        .iter()
        .find_map(|(site, driver)| match site {
            Site::Modifier(k, name) if *k == kind && prop_fields(name).contains(&field) => Some(*driver),
            _ => None,
        })
        .or_else(|| base.iter().find(|(f, _)| *f == field).map(|(_, d)| *d))
        .unwrap_or(LIFECYCLE_DEFAULT)
}

/// The run of a lifecycle field (M6-08) from `from` to `to` with `driver`: `Enter` or `Exit` for a tween, `EnterSpring`
/// or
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

/// The state of one field after `now` (ADR 0067, ADR 0068). A first sight takes the target. A changed target starts a
/// run
/// from the value shown now: a driver's run (a spring keeps the velocity it has). A field with no driver jumps. An
/// unchanged target goes on with its run, if the run is the one the driver asks for, so a driver that disappears makes
/// the
/// field jump. A run still going is listed in `out`.
fn animate(
    previous: Option<Prop>,
    target: Value,
    drive: Option<Driver>,
    now: i64,
    field: Field,
    out: &mut Vec<Animation>,
) -> Prop {
    let Some(previous) = previous else {
        return Prop { target, run: None };
    };
    let run = if previous.target != target {
        start(&previous, target, drive, now, field)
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
fn start(previous: &Prop, target: Value, drive: Option<Driver>, now: i64, field: Field) -> Option<Run> {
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
        // Without a driver the field jumps.
        None => None,
    }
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

/// The fields a named property drives (M6): `padding` its four sides, `padding_x` left and right, `size` the text size,
/// ...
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

/// The helpers that the motion tests share: the props of a motion (`$motion:` props, ADR 0077) and the prelude enum
/// `Motion`.
#[cfg(test)]
pub(crate) mod test_values {
    use kachel_ir::{Owned, Ty};
    use kachel_rt::build::variant;
    use kachel_rt::typeinfo::{install_enums, type_info, EnumDecl};
    use std::sync::Arc;

    pub(crate) fn label(name: &str) -> Arc<str> {
        Arc::from(name)
    }

    /// A record of floats, such as `{ opacity = 0.5 }`: the value of a `starting` or `exiting` block.
    pub(crate) fn float_block(fields: &[(&str, f64)]) -> Owned {
        let ty = Ty::Record(fields.iter().map(|(label, _)| (label.to_string(), Ty::Float)).collect(), None);
        Owned::new(fields.iter().map(|(_, value)| value.to_bits()).collect(), type_info(&ty))
    }

    /// The id of the test's `Motion` enum: any id that no other test installs.
    const MOTION_ENUM: usize = 77;

    /// A value of the prelude enum `Motion` (ADR 0077) with tag `tag`, its payload parts and their words.
    pub(crate) fn motion_value(tag: u64, parts: Vec<(Ty, Vec<bool>)>, words: Vec<u64>) -> Owned {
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

    /// `Ease`, `Linear` and the other curves: a `Duration` payload in ms.
    pub(crate) fn curve(tag: u64, duration_ms: u64) -> Owned {
        motion_value(tag, vec![(Ty::Duration, vec![false])], vec![duration_ms])
    }

    /// `Delay(duration, motion)`: the inner motion is shared into the variant object.
    pub(crate) fn delay(duration_ms: u64, inner: Owned) -> Owned {
        let inner_word = inner.clone().into_words()[0];
        motion_value(9, vec![(Ty::Duration, vec![false]), (motion_ty(), vec![true])], vec![duration_ms, inner_word])
    }
    /// A `Spring` value: the record `{bounce: float, duration: Duration}`, its fields in label order.
    pub(crate) fn spring_record(duration_ms: i64, bounce: f64) -> Owned {
        let ty = Ty::Record(vec![("bounce".into(), Ty::Float), ("duration".into(), Ty::Duration)], None);
        Owned::new(vec![bounce.to_bits(), duration_ms as u64], type_info(&ty))
    }

    /// A preset of `Motion` (a fieldless variant).
    pub(crate) fn preset(tag: u64) -> Owned {
        motion_value(tag, Vec::new(), Vec::new())
    }

    /// `Spring({duration, bounce})`: the record of its payload, its fields in label order.
    pub(crate) fn spring_motion(duration_ms: i64, bounce: f64) -> Owned {
        let record = Ty::Record(vec![("bounce".into(), Ty::Float), ("duration".into(), Ty::Duration)], None);
        motion_value(3, vec![(record, vec![false, false])], vec![bounce.to_bits(), duration_ms as u64])
    }
}

#[cfg(test)]
mod tests {
    use super::test_values::{curve, delay, float_block, label};
    use super::*;
    use crate::style;
    use crate::Kind;
    use kachel_ir::Owned;
    use std::sync::Arc;

    const RED: [u8; 4] = [0xff, 0, 0, 0xff];
    const BLUE: [u8; 4] = [0, 0, 0xff, 0xff];
    const GREEN: [u8; 4] = [0, 0xff, 0, 0xff];

    /// A box whose colour is `color`, with the props `props` (its motion), and no children.
    fn node(color: [u8; 4], props: Vec<(Arc<str>, Owned)>) -> Node {
        let look = Look::of(&props, &Default::default());
        let computed = Computed { color, ..style::NONE };
        let folded = style::Folded { computed, inherited: Vec::new(), inherit: style::Inherit::default() };
        let data = crate::NodeData { kind: Kind::Box, look, id: None, handlers: crate::Handlers::default() };
        let mut node = Node::new(Arc::from("0"), Arc::new(data), Vec::new());
        node.folded = Some(folded);
        node
    }

    /// A box whose colour glides with `Linear(200ms)`.
    fn gliding(color: [u8; 4]) -> Node {
        node(color, vec![(label("$motion:color"), curve(8, 200))])
    }

    /// A box whose colour glides with `Delay(100ms, Linear(200ms))`.
    fn delayed(color: [u8; 4]) -> Node {
        node(color, vec![(label("$motion:color"), delay(100, curve(8, 200)))])
    }

    fn colour(node: &Node) -> [u8; 4] {
        node.folded.as_ref().expect("a built-in node").computed.color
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

    /// A first sight takes its value and animates nothing; a change at t=0 with a 200ms linear glide shows the middle
    /// colour at 100ms and the target at 200ms, with no animation left.
    #[test]
    fn a_change_glides_and_ends_on_the_target() {
        let mut motion = Motion::default();
        assert!(!motion.step(&mut gliding(RED), None, 0), "first sight does not animate");
        let mut n = gliding(BLUE);
        assert!(motion.step(&mut n, None, 0));
        assert_eq!(n.animations.len(), 1);
        assert_eq!(n.animations[0].kind, "tween");
        let mut n = gliding(BLUE);
        assert!(motion.step(&mut n, None, 100));
        assert_eq!(colour(&n), mix(RED, BLUE, 0.5));
        assert_eq!(n.animations[0].progress, 0.5);
        let mut n = gliding(BLUE);
        assert!(!motion.step(&mut n, None, 200), "the glide is over at its end");
        assert_eq!(colour(&n), BLUE);
        assert!(n.animations.is_empty());
    }

    /// A change in the middle of a glide starts from the colour shown then, with the full duration.
    #[test]
    fn an_interrupted_glide_starts_from_the_shown_colour() {
        let mut motion = Motion::default();
        motion.step(&mut gliding(RED), None, 0);
        motion.step(&mut gliding(BLUE), None, 0);
        motion.step(&mut gliding(BLUE), None, 100);
        let shown = mix(RED, BLUE, 0.5);
        let mut n = gliding(GREEN);
        assert!(motion.step(&mut n, None, 100));
        assert_eq!(colour(&n), shown, "the shown colour is the start");
        assert_eq!(n.animations[0].from, Value::Color(shown));
        assert_eq!(n.animations[0].to, Value::Color(GREEN));
        let mut n = gliding(GREEN);
        motion.step(&mut n, None, 200);
        assert_eq!(colour(&n), mix(shown, GREEN, 0.5), "half of the full 200ms later");
    }

    /// A box with the computed values `c` and the props `props` (its motion).
    fn with_computed(c: Computed, props: Vec<(Arc<str>, Owned)>) -> Node {
        let mut n = node(c.color, props);
        n.folded.as_mut().expect("a built-in node").computed = c;
        n
    }

    /// `delay_ms` holds the value the field shows until the delay has passed, then the glide runs (#111). The run is
    /// listed from the change with progress 0.
    #[test]
    fn a_delay_holds_the_from_value_then_runs() {
        let mut motion = Motion::default();
        motion.step(&mut delayed(RED), None, 0);
        motion.step(&mut delayed(BLUE), None, 0);
        let mut n = delayed(BLUE);
        assert!(motion.step(&mut n, None, 50));
        assert_eq!(colour(&n), RED, "the from value during the delay");
        assert_eq!(n.animations[0].progress, 0.0);
        let mut n = delayed(BLUE);
        assert!(motion.step(&mut n, None, 200));
        assert_eq!(colour(&n), mix(RED, BLUE, 0.5), "100ms into a run of 200ms");
        let mut n = delayed(BLUE);
        assert!(!motion.step(&mut n, None, 300), "the run ends at delay + duration");
        assert_eq!(colour(&n), BLUE);
    }

    /// A glide interpolates the translate and the scale (#111).
    #[test]
    fn a_glide_interpolates_translate_and_scale() {
        let props = || vec![(label("$motion:translate_x"), curve(8, 200)), (label("$motion:scale"), curve(8, 200))];
        let mut c = style::NONE;
        let mut motion = Motion::default();
        motion.step(&mut with_computed(c, props()), None, 0);
        c.translate = [8.0, 0.0];
        c.scale = 0.5;
        let mut n = with_computed(c, props());
        assert!(motion.step(&mut n, None, 0));
        let mut n = with_computed(c, props());
        assert!(motion.step(&mut n, None, 100));
        let shown = n.folded.as_ref().expect("a built-in node").computed;
        assert!((shown.translate[0] - 4.0).abs() < 1e-6, "halfway: {:?}", shown.translate);
        assert!((shown.scale - 0.75).abs() < 1e-6, "halfway: {}", shown.scale);
    }

    /// A glide of the bar's width and colour (#253): at 100ms of 200 the width is 6 and the colour the middle of red
    /// and blue, at 200ms both are the targets and no run is left.
    #[test]
    fn a_bar_glide_interpolates_width_and_colour() {
        let props = || vec![(label("$motion:bar_width"), curve(8, 200)), (label("$motion:bar_color"), curve(8, 200))];
        let mut c = style::NONE;
        c.bar_width = Some(4.0);
        c.bar_color = Some(RED);
        let mut motion = Motion::default();
        motion.step(&mut with_computed(c, props()), None, 0);
        c.bar_width = Some(8.0);
        c.bar_color = Some(BLUE);
        let mut n = with_computed(c, props());
        assert!(motion.step(&mut n, None, 0));
        let mut n = with_computed(c, props());
        assert!(motion.step(&mut n, None, 100));
        let shown = n.folded.as_ref().expect("a built-in node").computed;
        assert_eq!(shown.bar_width, Some(6.0), "halfway");
        assert_eq!(shown.bar_color, Some(mix(RED, BLUE, 0.5)), "halfway");
        let mut n = with_computed(c, props());
        assert!(!motion.step(&mut n, None, 200), "the glide is over at its end");
        let shown = n.folded.as_ref().expect("a built-in node").computed;
        assert_eq!(shown.bar_width, Some(8.0));
        assert_eq!(shown.bar_color, Some(BLUE));
        assert!(n.animations.is_empty());
    }

    /// A bar width that was unset and is now set runs no glide: it shows the new width at once (#253).
    #[test]
    fn a_bar_width_set_for_the_first_time_shows_at_once() {
        let props = || vec![(label("$motion:bar_width"), curve(8, 200))];
        let mut motion = Motion::default();
        motion.step(&mut with_computed(style::NONE, props()), None, 0);
        let mut c = style::NONE;
        c.bar_width = Some(8.0);
        let mut n = with_computed(c, props());
        assert!(!motion.step(&mut n, None, 0), "no run from unset");
        assert_eq!(n.folded.as_ref().expect("a built-in node").computed.bar_width, Some(8.0));
        assert!(n.animations.is_empty());
    }

    /// A glide of the padding moves every side, and the run is listed as a tween (#111).
    #[test]
    fn a_glide_of_padding_moves_every_side() {
        let props = || vec![(label("$motion:padding"), curve(8, 200))];
        let mut c = style::NONE;
        let mut motion = Motion::default();
        motion.step(&mut with_computed(c, props()), None, 0);
        c.padding = [8.0; 4];
        let mut n = with_computed(c, props());
        assert!(motion.step(&mut n, None, 0));
        assert_eq!(n.animations[0].property, "padding_top");
        let mut n = with_computed(c, props());
        assert!(motion.step(&mut n, None, 100));
        let shown = n.folded.as_ref().expect("a built-in node").computed;
        for side in shown.padding {
            assert!((side - 4.0).abs() < 1e-6, "halfway: {:?}", shown.padding);
        }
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
        for (i, field) in Field::ALL.into_iter().enumerate() {
            let value =
                if field.is_color() { Value::Color([i as u8, 2, 3, 255]) } else { Value::Length(i as f32 + 0.5) };
            field.set(&mut c, value);
            assert_eq!(field.get(&c), Some(value), "{}", field.name());
        }
        assert_eq!(
            Field::ALL.len(),
            29,
            "the three colours of a text field (#254, #255) and `x`, `y` (#399) are fields too"
        );
        let names: std::collections::HashSet<&str> = Field::ALL.iter().map(|f| f.name()).collect();
        assert_eq!(names.len(), Field::ALL.len(), "the names are unique");
    }

    /// An optional length that is not set has no value, so it is never animated.
    #[test]
    fn an_unset_optional_length_has_no_value() {
        let c = style::NONE;
        assert_eq!(c.width, None);
        assert_eq!(Field::BarWidth.get(&c), None, "a bar width that is not set is not animated (#253)");
        assert_eq!(Field::BarColor.get(&c), None, "a bar colour that is not set is not animated (#253)");
        assert_eq!(Field::Width.get(&c), None);
        assert_eq!(Field::MaxHeight.get(&c), None);
        assert_eq!(Field::Gap.get(&c), Some(Value::Length(0.0)));
    }

    /// Reduce Motion (#124): a translate glide jumps to its target at once and runs nothing. Without Reduce Motion the
    /// same
    /// change runs (the control).
    #[test]
    fn reduced_a_translate_glide_jumps() {
        let props = || vec![(label("$motion:translate_x"), curve(8, 200))];
        let mut c = style::NONE;
        let mut motion = Motion::new(true);
        motion.step(&mut with_computed(c, props()), None, 0);
        c.translate = [8.0, 0.0];
        let mut n = with_computed(c, props());
        assert!(!motion.step(&mut n, None, 0), "no run under Reduce Motion");
        assert_eq!(n.folded.as_ref().expect("a built-in node").computed.translate, [8.0, 0.0], "the target at once");
        assert!(n.animations.is_empty());
        let mut control = Motion::new(false);
        control.step(&mut with_computed(style::NONE, props()), None, 0);
        let mut n = with_computed(c, props());
        assert!(control.step(&mut n, None, 0), "the same change runs with Reduce Motion off");
    }

    /// Reduce Motion (#124): a colour glide still runs for its full duration, half-way at 100 ms of 200.
    #[test]
    fn reduced_a_colour_glide_still_runs() {
        let mut motion = Motion::new(true);
        motion.step(&mut gliding(RED), None, 0);
        assert!(motion.step(&mut gliding(BLUE), None, 0), "the colour runs");
        let mut n = gliding(BLUE);
        assert!(motion.step(&mut n, None, 100));
        assert_eq!(colour(&n), mix(RED, BLUE, 0.5));
        let mut n = gliding(BLUE);
        assert!(!motion.step(&mut n, None, 200));
        assert_eq!(colour(&n), BLUE);
    }

    /// Without a motion the change is a jump.
    #[test]
    fn a_change_without_a_motion_jumps() {
        let mut motion = Motion::default();
        motion.step(&mut node(RED, Vec::new()), None, 0);
        let mut n = node(BLUE, Vec::new());
        assert!(!motion.step(&mut n, None, 0));
        assert_eq!(colour(&n), BLUE);
        assert!(n.animations.is_empty());
    }

    /// A text `ident` with an `exiting` block that fades it to 0.5 (as a golden lifecycle case writes it) and no
    /// children.
    fn leaving_text(ident: &str) -> Node {
        let look = Look::of(&[(label("exiting"), float_block(&[("opacity", 0.5)]))], &Default::default());
        let data = crate::NodeData {
            kind: Kind::Text { text: ident.to_string() },
            look,
            id: None,
            handlers: crate::Handlers::default(),
        };
        let mut node = Node::new(Arc::from(ident), Arc::new(data), Vec::new());
        node.folded =
            Some(style::Folded { computed: style::NONE, inherited: Vec::new(), inherit: style::Inherit::default() });
        node
    }

    /// A row `row` with the texts `idents` below it, each with an `exiting` block.
    fn row_of(idents: &[&str]) -> Node {
        let children = idents.iter().map(|ident| leaving_text(ident)).collect();
        let data =
            crate::NodeData { kind: Kind::Row, look: Look::default(), id: None, handlers: crate::Handlers::default() };
        Node::new(Arc::from("row"), Arc::new(data), children)
    }

    /// Of a row a, b, c, b leaves in the second frame and c in the third, 10 ms later. c leaves beside the ghost
    /// of b, and
    /// keeps its place after it: the children are a, b, c in this order, the last two leaving.
    #[test]
    fn a_node_that_leaves_beside_a_ghost_keeps_its_place() {
        let mut motion = Motion::default();
        let mut first = row_of(&["a", "b", "c"]);
        motion.step(&mut first, None, 0);
        let mut second = row_of(&["a", "c"]);
        motion.step(&mut second, Some(&first), 0);
        let mut third = row_of(&["a"]);
        motion.step(&mut third, Some(&second), 10);
        let idents: Vec<&str> = third.children.iter().map(|child| &*child.ident).collect();
        assert_eq!(idents, ["a", "b", "c"]);
        let leaving: Vec<bool> = third.children.iter().map(|child| child.exiting).collect();
        assert_eq!(leaving, [false, true, true]);
    }

    /// A box that moves in from a `starting` width of 0 with a picture in `state` (ADR 0091): its own width is 60,
    /// its opacity 1, and `starting` sets no opacity.
    fn waiting_box(state: kachel_image::State) -> Node {
        use crate::look::Plain;
        let picture = PaintItem::Image {
            key: kachel_image::Key::Path("held.jpg".into()),
            state,
            fit: kachel_image::Fit::Stretch,
            slice: 0.0,
        };
        let props = vec![
            ("width", Plain::Length(60.0)),
            ("opacity", Plain::Float(1.0)),
            ("paint", Plain::Paint(vec![picture].into())),
        ];
        let blocks = vec![(ModifierKind::Starting, vec![("width", Plain::Length(0.0))])];
        let look = Look { props, blocks, ..Look::default() };
        let data = crate::NodeData { kind: Kind::Box, look, id: None, handlers: crate::Handlers::default() };
        let mut node = Node::new(Arc::from("picture"), Arc::new(data), Vec::new());
        // The style as the layout folds it: the box is 60 wide and fully opaque.
        let computed = Computed { width: Some(60.0), opacity: 1.0, ..style::NONE };
        let folded = style::Folded { computed, inherited: Vec::new(), inherit: style::Inherit::default() };
        node.folded = Some(folded);
        node
    }

    /// Reduce Motion (#124) with a picture that waits (ADR 0091): a box that moves in shows opacity 0 at its place
    /// while its picture loads, then fades in once the picture has failed (a failed picture ends the wait too).
    #[test]
    fn reduced_a_waiting_box_shows_opacity_zero_then_fades_in() {
        let mut motion = Motion::new(true);
        let mut waiting = waiting_box(kachel_image::State::Loading);
        assert!(!motion.step(&mut waiting, None, 0), "a waiting box runs nothing");
        let shown = waiting.folded.as_ref().expect("a built-in node").computed;
        assert_eq!(shown.opacity, 0.0, "it shows opacity 0");
        assert_eq!(shown.width, Some(60.0), "at its own width, at its place");

        let failed = || waiting_box(kachel_image::State::Failed("unread".into()));
        let mut n = failed();
        assert!(motion.step(&mut n, None, 0), "the fade runs once the picture has failed");
        assert_eq!(n.folded.as_ref().expect("a built-in node").computed.opacity, 0.0, "the fade starts at 0");

        let mut n = failed();
        assert!(motion.step(&mut n, None, REDUCED_FADE_MS / 2), "the fade goes on");
        let halfway = n.folded.as_ref().expect("a built-in node").computed.opacity;
        assert!(halfway > 0.0 && halfway < 1.0, "halfway the fade is between 0 and 1: {halfway}");

        let mut n = failed();
        assert!(!motion.step(&mut n, None, REDUCED_FADE_MS), "the fade is over");
        assert_eq!(n.folded.as_ref().expect("a built-in node").computed.opacity, 1.0, "it is shown at its opacity");
    }
}

#[cfg(test)]
mod driver_tests {
    use super::test_values::{curve, label, spring_motion};
    use super::*;
    use kachel_ir::Owned;
    use std::sync::Arc;

    /// Reduce Motion (#124): a width driven by a spring jumps to its target, and no spring runs (the control runs one).
    #[test]
    fn reduced_a_width_spring_jumps() {
        let driven = |width: f32| {
            let mut c = style::NONE;
            c.width = Some(width);
            let mut n = boxed(vec![(label("$motion:width"), spring_motion(300, 0.0))], false, false);
            n.folded = Some(style::Folded { computed: c, inherited: Vec::new(), inherit: style::Inherit::default() });
            n
        };
        let mut motion = Motion::new(true);
        motion.step(&mut driven(100.0), None, 0);
        let mut n = driven(200.0);
        assert!(!motion.step(&mut n, None, 0), "no spring under Reduce Motion");
        assert_eq!(n.folded.as_ref().expect("a built-in node").computed.width, Some(200.0));
        assert!(n.animations.is_empty());
        let mut control = Motion::new(false);
        control.step(&mut driven(100.0), None, 0);
        assert!(control.step(&mut driven(200.0), None, 0), "the spring runs with Reduce Motion off");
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
    fn boxed(props: Vec<(Arc<str>, Owned)>, hovered: bool, pressed: bool) -> Node {
        let look = Look::of(&props, &Default::default());
        let data = crate::NodeData { kind: crate::Kind::Box, look, id: None, handlers: crate::Handlers::default() };
        let mut node = Node::new(Arc::from("0"), Arc::new(data), Vec::new());
        node.hovered = hovered;
        node.pressed = pressed;
        node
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

    /// One frame of `field` at `now`: the state `before` moves towards `target` under `drive`.
    fn frame(before: Prop, target: Value, drive: Driver, field: Field, now: i64) -> Prop {
        animate(Some(before), target, Some(drive), now, field, &mut Vec::new())
    }

    fn length(p: &Prop, now: i64) -> f32 {
        match p.shown(now) {
            Value::Length(x) => x,
            Value::Color(_) | Value::Float(_) => panic!("a length"),
        }
    }

    /// The spring run of a prop, which must have one.
    fn spring_of(p: &Prop) -> Spring {
        match p.run {
            Some(Run::Spring(s)) => s,
            other => panic!("a spring run, got {other:?}"),
        }
    }

    /// Frames of 16 ms from 0 to `until` towards `target`, starting at `from`; returns the last prop and the largest
    /// length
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

    /// The analytic velocity is the derivative of the analytic position, for an oscillating and a critically damped
    /// spring.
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
        let (p, _) = drive_to(red, blue, SPRING, Field::Color, 3000);
        assert!(p.run.is_none());
        assert_eq!(p.shown(3000), blue);
    }

    /// A field whose driver disappears (its prop has none any more) jumps to the new target.
    #[test]
    fn a_driver_that_disappears_makes_the_field_jump() {
        let p = frame(Prop { target: Value::Length(0.0), run: None }, Value::Length(100.0), SPRING, Field::Width, 0);
        assert!(p.run.is_some());
        let mut out = Vec::new();
        let q = animate(Some(p), Value::Length(50.0), None, 100, Field::Width, &mut out);
        assert!(q.run.is_none());
        assert_eq!(q.shown(100), Value::Length(50.0));
        assert!(out.is_empty());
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
        stack_frame(prev, target, linear(), &[], now, false, StackKind::Paint)
    }

    /// The source of a shader effect for the tests: one float parameter (#174).
    const FX: &str = "\
struct Params {
    amount: f32,
}

fn effect(in: Input, p: Params) -> vec4f {
    return vec4f(p.amount);
}
";

    /// One effect layer of `file` with the float `amount` (#174): a shader paint of the effect's use.
    fn fx(file: &str, amount: f32) -> PaintItem {
        let shader =
            Arc::new(kachel_shader::compile(FX, kachel_shader::Use::Effect).expect("the test shader compiles"));
        PaintItem::Shader { file: file.into(), shader, args: vec![("amount".into(), ShaderValue::Float(amount))] }
    }

    /// The `amount` drivers of the effect's one layer (#174): a linear driver of 200 ms, as `effect.amount` would give.
    fn fx_args() -> Vec<ArgDriver> {
        vec![(0, "amount".to_string(), linear().expect("a linear driver"))]
    }

    /// An effect glides its float argument on the motion of `effect.amount` (#174): halfway through 200 ms it is 0.5.
    #[test]
    fn an_effect_glides_its_float_argument() {
        let args = fx_args();
        let first = stack_frame(None, vec![fx("fx.wgsl", 0.0)], None, &args, 0, false, StackKind::Effect);
        let second = stack_frame(Some(&first), vec![fx("fx.wgsl", 1.0)], None, &args, 0, false, StackKind::Effect);
        let run = second.run.as_ref().expect("the argument glides");
        match &run.shown(100)[0].0 {
            PaintItem::Shader { args, .. } => assert_eq!(args[0].1, ShaderValue::Float(0.5)),
            other => panic!("a shader, got {other:?}"),
        }
        let animations = run.arg_animations(100);
        assert_eq!(animations.len(), 1);
        assert_eq!(animations[0].property.as_ref(), "effect.amount");
        assert_eq!(animations[0].progress, 0.5);
    }

    /// An effect of another file jumps: no run and no animation (#174), where a paint stack would cross-fade.
    #[test]
    fn an_effect_of_another_file_jumps() {
        let first = stack_frame(None, vec![fx("a.wgsl", 0.0)], linear(), &[], 0, false, StackKind::Effect);
        let second = stack_frame(Some(&first), vec![fx("b.wgsl", 1.0)], linear(), &[], 0, false, StackKind::Effect);
        assert!(second.run.is_none());
    }

    /// An effect that appears, or goes away, jumps as well: the stack has no layer on one side (#174).
    #[test]
    fn an_effect_that_appears_or_goes_away_jumps() {
        let none = stack_frame(None, vec![], linear(), &[], 0, false, StackKind::Effect);
        let shown = stack_frame(Some(&none), vec![fx("fx.wgsl", 1.0)], linear(), &[], 0, false, StackKind::Effect);
        assert!(shown.run.is_none());
        let gone = stack_frame(Some(&shown), vec![], linear(), &[], 0, false, StackKind::Effect);
        assert!(gone.run.is_none());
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

    /// A fade interrupted halfway goes back from the layers it shows, with their alphas (M6-07): the shown layers fade
    /// out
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

    /// A picture of `slice` logical pixels in a stack, with a path that is not read (a failed picture needs no file).
    fn picture(slice: f32) -> PaintItem {
        PaintItem::Image {
            key: kachel_image::Key::Path("a.png".into()),
            state: kachel_image::State::Failed("unread".into()),
            fit: kachel_image::Fit::Stretch,
            slice,
        }
    }

    /// Reduce Motion (#124, #175): the slice of a picture jumps to its new value at once, and the same change without
    /// Reduce Motion glides (the control, halfway at 100 ms of 200).
    #[test]
    fn reduced_a_picture_slice_jumps() {
        let first = stack_frame(None, vec![picture(2.0)], linear(), &[], 0, true, StackKind::Paint);
        let second = stack_frame(Some(&first), vec![picture(6.0)], linear(), &[], 0, true, StackKind::Paint);
        let run = second.run.as_ref().expect("the change runs");
        assert_eq!(run.mode_name(), "glide", "the picture glides as a stack of pictures does");
        assert_eq!(run.shown(0)[0].0, picture(6.0), "under Reduce Motion the slice is the new one at once");
        let first = stack_frame(None, vec![picture(2.0)], linear(), &[], 0, false, StackKind::Paint);
        let second = stack_frame(Some(&first), vec![picture(6.0)], linear(), &[], 0, false, StackKind::Paint);
        let run = second.run.as_ref().expect("the control runs");
        assert_eq!(run.shown(0)[0].0, picture(2.0), "without Reduce Motion it starts at the old slice");
        assert_eq!(run.shown(100)[0].0, picture(4.0), "and is halfway at 100 ms");
    }

    /// Under Reduce Motion (#124) a change of a stack that would glide cross-fades instead, over the same duration.
    #[test]
    fn reduced_motion_cross_fades_a_stack_that_would_glide() {
        let first = stack_frame(None, vec![border(2.0, BLACK)], linear(), &[], 0, true, StackKind::Paint);
        let second = stack_frame(Some(&first), vec![border(6.0, WHITE)], linear(), &[], 0, true, StackKind::Paint);
        let run = second.run.as_ref().expect("a fade runs");
        assert_eq!(run.mode_name(), "fade");
        let alphas: Vec<f32> = run.shown(100).iter().map(|(_, alpha)| *alpha).collect();
        assert_eq!(alphas, [0.5, 0.5]);
    }

    /// A fill with its own motion in a stack that glides (M6-07c): `[Fill(red ~ Linear 100), Border(2px)] ~ Linear 400`
    /// to
    /// `[Fill(blue), Border(6px)]`. At 50 ms the fill is halfway on its own 100 ms and the border is 2.5px on the
    /// stack's
    /// 400 ms; at 100 ms the fill is blue and the border 3px. The running arguments are listed as `paint[0].color`, and
    /// `paint[1].width` (on the stack's motion).
    #[test]
    fn an_argument_glides_under_its_own_driver() {
        let stack = Some(Driver::Tween { duration_ms: 400, easing: Easing::Linear, delay_ms: 0 });
        let fill = Driver::Tween { duration_ms: 100, easing: Easing::Linear, delay_ms: 0 };
        let args: Vec<ArgDriver> = vec![(0, "color".into(), fill)];
        let first =
            stack_frame(None, vec![PaintItem::Fill(RED), border(2.0, WHITE)], stack, &args, 0, false, StackKind::Paint);
        let second = stack_frame(
            Some(&first),
            vec![PaintItem::Fill(BLUE), border(6.0, WHITE)],
            stack,
            &args,
            0,
            false,
            StackKind::Paint,
        );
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

#[cfg(test)]
mod advance_tests {
    use super::*;
    use crate::look::{Look, Plain, Site};
    use crate::{Handlers, Keyboard, NodeData, Position};

    const BLACK: [u8; 4] = [0, 0, 0, 255];
    const WHITE: [u8; 4] = [255, 255, 255, 255];
    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    /// The times the nodes are compared at: a run of 200 ms, up to and past its end.
    const TIMES: &[i64] = &[0, 16, 50, 100, 199, 200, 216];

    /// What `Motion::advance` answered at one time, next to what `step` shows then.
    struct Seen {
        ghost_left: bool,
        running: bool,
        child_runs: bool,
    }

    /// A tween of `duration_ms` with `Ease`, without a delay.
    fn tween(duration_ms: i64) -> Driver {
        Driver::Tween { duration_ms, easing: Easing::Default, delay_ms: 0 }
    }

    /// A spring of `duration_ms` with a bounce of 0.3, without a delay.
    fn spring(duration_ms: i64) -> Driver {
        Driver::Spring { duration_ms, bounce: 0.3, delay_ms: 0 }
    }

    /// An element of `kind` with the look `look`, the folded values `computed` (inheriting `inherited`) and the
    /// children.
    fn element(
        ident: &str,
        kind: Kind,
        look: Look,
        computed: Computed,
        inherited: Vec<&'static str>,
        children: Vec<Node>,
    ) -> Node {
        let data = Arc::new(NodeData { kind, look, id: None, handlers: Handlers::default() });
        let mut node = Node::new(Arc::from(ident), data, children);
        node.folded = Some(style::Folded { computed, inherited, inherit: style::Inherit::default() });
        node
    }

    /// A component, which has no style of its own: its only child is the element it returns.
    fn component(ident: &str, children: Vec<Node>) -> Node {
        let kind = Kind::Component { component: "c".to_string() };
        let data = Arc::new(NodeData { kind, look: Look::default(), id: None, handlers: Handlers::default() });
        Node::new(Arc::from(ident), data, children)
    }

    /// A look with the props `props`, the motions `motions` and the modifier blocks `blocks`.
    fn look(
        props: Vec<(&'static str, Plain)>,
        motions: Vec<(Site, Driver)>,
        blocks: Vec<(ModifierKind, Vec<(&'static str, Plain)>)>,
    ) -> Look {
        Look { props, blocks, motions, ..Look::default() }
    }

    /// Asserts that the node `stepped` (by `step`) and the node `advanced` (by `advance`) show the same at `at`, and
    /// so do their children.
    fn same_nodes(stepped: &Node, advanced: &Node, at: &str) {
        assert_eq!(stepped.ident, advanced.ident, "{at}: the identity");
        assert_eq!(
            stepped.folded.as_ref().map(|f| f.computed),
            advanced.folded.as_ref().map(|f| f.computed),
            "{at}: the computed values of {}",
            stepped.ident
        );
        assert_eq!(stepped.animations, advanced.animations, "{at}: the animations of {}", stepped.ident);
        assert_eq!(stepped.paint_shown, advanced.paint_shown, "{at}: the paint shown of {}", stepped.ident);
        assert_eq!(stepped.paint_run, advanced.paint_run, "{at}: the paint run of {}", stepped.ident);
        assert_eq!(stepped.exiting, advanced.exiting, "{at}: exiting of {}", stepped.ident);
        assert_eq!(stepped.moving, advanced.moving, "{at}: moving of {}", stepped.ident);
        assert_eq!(stepped.children.len(), advanced.children.len(), "{at}: the children of {}", stepped.ident);
        for (i, (x, y)) in stepped.children.iter().zip(&advanced.children).enumerate() {
            same_nodes(x, y, &format!("{at}/{i}"));
        }
    }

    /// Steps one motion and advances another over the frames of `frames`, and asserts after each time that both show
    /// the same. `frames(t)` is the tree the program builds at `t`: it is the tree before the change for `t < 0`, and
    /// the tree after it from 0 on. The frames before the change and the change itself are stepped by both. Each of
    /// `times` then goes on by `step` (the fresh tree of `frames`) on one motion and by `advance` (the tree it has) on
    /// the other. Returns what `advance` answered at each time.
    fn same_as_step(frames: impl Fn(i64) -> Node, times: &[i64]) -> Vec<Seen> {
        let mut stepper = Motion::new(false);
        let mut advancer = Motion::new(false);
        let mut stepped = frames(-1);
        stepper.step(&mut stepped, None, -1);
        let mut advanced = frames(-1);
        advancer.step(&mut advanced, None, -1);
        let mut next = frames(0);
        stepper.step(&mut next, Some(&stepped), 0);
        stepped = next;
        let mut next = frames(0);
        advancer.step(&mut next, Some(&advanced), 0);
        advanced = next;
        same_nodes(&stepped, &advanced, "0");
        let mut seen = Vec::new();
        for &now in times {
            let mut next = frames(now);
            stepper.step(&mut next, Some(&stepped), now);
            stepped = next;
            let ghost_left = advancer.advance(&mut advanced, now);
            same_nodes(&stepped, &advanced, &format!("at {now}"));
            assert_eq!(stepper.is_running(), advancer.is_running(), "running at {now}");
            assert_eq!(stepper.has_child_runs(), advancer.has_child_runs(), "child runs at {now}");
            seen.push(Seen { ghost_left, running: advancer.is_running(), child_runs: advancer.has_child_runs() });
        }
        seen
    }

    #[test]
    fn advance_shows_what_step_shows_for_a_tween() {
        let frame = |now: i64| {
            let (opacity, padding) = if now < 0 { (1.0, 0.0) } else { (0.5, 8.0) };
            let mut c = style::NONE;
            c.opacity = opacity;
            c.padding = [padding; 4];
            let motions = vec![(Site::Named("opacity"), tween(200)), (Site::Named("padding"), tween(200))];
            element("0", Kind::Box, look(Vec::new(), motions, Vec::new()), c, Vec::new(), Vec::new())
        };
        let seen = same_as_step(frame, TIMES);
        assert!(seen[1].running, "the glide runs at 16 ms");
        assert!(!seen[6].running, "the glide is over at 216 ms");
    }

    #[test]
    fn advance_shows_what_step_shows_for_a_spring() {
        let frame = |now: i64| {
            let mut c = style::NONE;
            c.width = Some(if now < 0 { 100.0 } else { 200.0 });
            let motions = vec![(Site::Named("width"), spring(300))];
            element("0", Kind::Box, look(Vec::new(), motions, Vec::new()), c, Vec::new(), Vec::new())
        };
        let times: Vec<i64> = (0..=1200).step_by(16).collect();
        let seen = same_as_step(frame, &times);
        assert!(seen[1].running, "the spring runs at 16 ms");
        assert!(!seen.last().expect("a time").running, "the spring has settled by 1200 ms");
    }

    #[test]
    fn advance_shows_what_step_shows_for_an_inherited_color() {
        let frame = |now: i64| {
            let color = if now < 0 { RED } else { BLUE };
            let mut c = style::NONE;
            c.color = color;
            let motions = vec![(Site::Named("color"), tween(200))];
            let mut text = style::NONE;
            text.color = color;
            let label = Kind::Text { text: "x".to_string() };
            let text = element("0/0/0", label, Look::default(), text, vec!["color"], Vec::new());
            let boxed = element(
                "0",
                Kind::Box,
                look(Vec::new(), motions, Vec::new()),
                c,
                Vec::new(),
                vec![component("0/0", vec![text])],
            );
            boxed
        };
        let seen = same_as_step(frame, TIMES);
        assert!(seen[1].running, "the colour glides at 16 ms");
    }

    #[test]
    fn advance_shows_what_step_shows_for_a_paint_stack() {
        let frame = |now: i64| {
            let before = now < 0;
            let paint = |from: Vec<PaintItem>, to: Vec<PaintItem>| Plain::Paint(if before { from } else { to });
            let glide = element(
                "0/0",
                Kind::Box,
                look(
                    vec![(
                        "paint",
                        paint(
                            vec![PaintItem::Border { widths: [2.0; 4], color: BLACK }],
                            vec![PaintItem::Border { widths: [6.0; 4], color: WHITE }],
                        ),
                    )],
                    vec![(Site::Named("paint"), tween(200))],
                    Vec::new(),
                ),
                style::NONE,
                Vec::new(),
                Vec::new(),
            );
            let fade = element(
                "0/1",
                Kind::Box,
                look(
                    vec![(
                        "paint",
                        paint(
                            vec![PaintItem::Fill(RED)],
                            vec![PaintItem::Fill(BLUE), PaintItem::Border { widths: [1.0; 4], color: WHITE }],
                        ),
                    )],
                    vec![(Site::Named("paint"), tween(200))],
                    Vec::new(),
                ),
                style::NONE,
                Vec::new(),
                Vec::new(),
            );
            let argument = element(
                "0/2",
                Kind::Box,
                look(
                    vec![(
                        "paint",
                        paint(
                            vec![PaintItem::Fill(RED), PaintItem::Border { widths: [2.0; 4], color: WHITE }],
                            vec![PaintItem::Fill(BLUE), PaintItem::Border { widths: [6.0; 4], color: WHITE }],
                        ),
                    )],
                    vec![
                        (Site::Named("paint"), tween(400)),
                        (Site::PaintArg { layer: 0, arg: "color".into(), modifier: None }, tween(100)),
                    ],
                    Vec::new(),
                ),
                style::NONE,
                Vec::new(),
                Vec::new(),
            );
            element("0", Kind::Row, Look::default(), style::NONE, Vec::new(), vec![glide, fade, argument])
        };
        let seen = same_as_step(frame, TIMES);
        assert!(seen[1].running, "the stacks run at 16 ms");
    }

    #[test]
    fn advance_shows_what_step_shows_for_a_ghost() {
        let frame = |now: i64| {
            let stayer = element("0/0", Kind::Box, Look::default(), style::NONE, Vec::new(), Vec::new());
            let mut children = vec![stayer];
            if now < 0 {
                let exit_opacity = vec![(ModifierKind::Exiting, vec![("opacity", Plain::Float(0.5))])];
                children.push(element(
                    "0/1",
                    Kind::Box,
                    look(Vec::new(), Vec::new(), exit_opacity),
                    style::NONE,
                    Vec::new(),
                    Vec::new(),
                ));
                let paint = vec![("paint", Plain::Paint(vec![PaintItem::Fill(RED)]))];
                let exit_paint =
                    vec![(ModifierKind::Exiting, vec![("paint", Plain::Paint(vec![PaintItem::Fill(BLUE)]))])];
                children.push(element(
                    "0/2",
                    Kind::Box,
                    look(paint, Vec::new(), exit_paint),
                    style::NONE,
                    Vec::new(),
                    Vec::new(),
                ));
            }
            element("0", Kind::Row, Look::default(), style::NONE, Vec::new(), children)
        };
        let seen = same_as_step(frame, TIMES);
        let left: Vec<bool> = seen.iter().map(|s| s.ghost_left).collect();
        assert_eq!(left, [false, false, false, false, true, false, false], "the ghosts go at their end, once");
    }

    #[test]
    fn advance_shows_what_step_shows_for_a_panel_inside_a_bar() {
        let frame = |now: i64| {
            let mut c = style::NONE;
            c.opacity = if now < 0 { 1.0 } else { 0.5 };
            let motions = vec![(Site::Named("opacity"), tween(200))];
            let kind = Kind::Panel {
                position: Position::TopLeft,
                margin: 0.0,
                keyboard: Keyboard::Never,
                exclusive_zone: 0.0,
                click_through: false,
            };
            let panel = element("0/1", kind, look(Vec::new(), motions, Vec::new()), c, Vec::new(), Vec::new());
            let bar_child = element("0/0", Kind::Box, Look::default(), style::NONE, Vec::new(), Vec::new());
            element("0", Kind::Row, Look::default(), style::NONE, Vec::new(), vec![bar_child, panel])
        };
        let seen = same_as_step(frame, TIMES);
        assert!(seen.iter().all(|s| !s.running), "the bar has no run of its own");
        assert!(seen[1].child_runs && seen[3].child_runs, "the panel runs its own surface's run");
        assert!(!seen[5].child_runs, "the panel has settled at 200 ms");
    }
}
