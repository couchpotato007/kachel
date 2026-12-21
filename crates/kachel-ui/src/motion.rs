//! The transitions of a shell (ADR 0067). A node whose colours change animates from the colour it shows to the new one, on
//! the frame clock of its surface. `Motion` keeps, per surface and per node path, the last target of each animated colour
//! and the transition running on it. `Motion::step` runs after `layout` and before `paint`: it writes the shown colours
//! into the computed values and the running transitions into the node's `animations` (the scene's `animations`).
//!
//! Colours are interpolated in OKLab, premultiplied by alpha (Björn Ottosson's matrices, sRGB transfer functions).

use std::collections::HashMap;
use std::rc::Rc;

use crate::style::{Computed, Easing, Transition, UTILITIES};
use crate::{Node, Owned};

/// The interval between the frames of an animation in a headless run, in ms of fake time (ADR 0067).
pub const FRAME_MS: i64 = 16;

/// An animated field of a node (ADR 0068): a colour, the opacity, or a length in logical pixels. The names are those of
/// `computed_json`, with the sides suffixed. Transitions run on the colours; the springs and tweens of the drivers run on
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
}

impl Field {
    /// Every field, the colours first (the order of the animations of a node).
    pub const ALL: [Field; 25] = [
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
        }
    }

    /// Whether the field is a colour (its values are RGBA, and transitions run on it).
    pub fn is_color(self) -> bool {
        matches!(self, Field::Background | Field::Color | Field::BorderColor)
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
            _ => unreachable!("`{}` is set with a value of its own kind", self.name()),
        }
    }
}

/// The value of an animated field: a colour, or a length (logical pixels; the opacity is a plain number from 0 to 1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    Color([u8; 4]),
    Length(f32),
}

impl Value {
    /// The value as the scene shows it: `#rrggbbaa` for a colour, `12.5px` for a length, `0.5` for the opacity.
    pub fn text(self, field: Field) -> String {
        match self {
            Value::Color(color) => crate::style::hex(color),
            Value::Length(x) if field == Field::Opacity => x.to_string(),
            Value::Length(x) => format!("{x}px"),
        }
    }
}

/// A colour or length of a node that a transition or a driver runs on, as the scene shows it: the field, the values it goes
/// between, how far it is (a fraction of its duration) and its kind.
#[derive(Debug, Clone, PartialEq)]
pub struct Animation {
    pub field: Field,
    pub property: &'static str,
    pub from: Value,
    pub to: Value,
    pub progress: f64,
    pub kind: &'static str,
}

/// The group of colours in the bit set of a transition (`transition_colors`).
const GROUP_COLORS: u32 = 1;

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
    let premultiplied = |c: [u8; 4]| {
        let [l, a, b] = to_oklab([c[0], c[1], c[2]]);
        let alpha = f64::from(c[3]) / 255.0;
        [l * alpha, a * alpha, b * alpha, alpha]
    };
    let (p0, p1) = (premultiplied(from), premultiplied(to));
    let p: [f64; 4] = std::array::from_fn(|i| p0[i] + (p1[i] - p0[i]) * t);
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

/// A transition running on a field: it goes from `from` to `to` between `start_ms` and `start_ms + duration_ms`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Run {
    from: Value,
    to: Value,
    start_ms: i64,
    duration_ms: i64,
    easing: Easing,
}

impl Run {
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

/// The value between `from` and `to` at `t`: a colour by `mix`, a length linearly.
fn blend(from: Value, to: Value, t: f64) -> Value {
    match (from, to) {
        (Value::Color(a), Value::Color(b)) => Value::Color(mix(a, b, t)),
        (Value::Length(a), Value::Length(b)) => Value::Length(a + (b - a) * t as f32),
        _ => unreachable!("a run goes between values of one kind"),
    }
}

/// A field of a node: its last target (the value its style asks for) and the transition running towards it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Prop {
    target: Value,
    run: Option<Run>,
}

impl Prop {
    /// The value shown at `now`: the running transition's, else the target.
    fn shown(&self, now: i64) -> Value {
        match self.run {
            Some(run) => run.at(now),
            None => self.target,
        }
    }
}

/// The state of a node: its animated fields, each with its target and its running transition.
type NodeProps = Vec<(Field, Prop)>;

/// The transitions of one surface. The node paths are those of `mark`: `0` is the root, `0/2` its third child.
#[derive(Debug, Default)]
pub struct Motion {
    nodes: HashMap<String, NodeProps>,
    running: bool,
}

impl Motion {
    /// Whether a transition was still running after the last `step`.
    pub fn is_running(&self) -> bool {
        self.running
    }

    /// Writes the values shown at `now_ms` into the folded values of `root`, which `layout` has set, and records the
    /// transitions running on each node. A node seen for the first time takes its values without animating; a node that
    /// is not in `root` any more is forgotten. Returns whether a transition is still running.
    pub fn step(&mut self, root: &mut Node, now_ms: i64) -> bool {
        let mut next = HashMap::new();
        let mut running = false;
        visit(&self.nodes, root, "0", None, now_ms, &mut next, &mut running);
        self.nodes = next;
        self.running = running;
        running
    }
}

fn visit(
    prev: &HashMap<String, NodeProps>,
    node: &mut Node,
    path: &str,
    parent_color: Option<[u8; 4]>,
    now: i64,
    next: &mut HashMap<String, NodeProps>,
    running: &mut bool,
) {
    let previous: &[(Field, Prop)] = prev.get(path).map_or(&[], Vec::as_slice);
    let mut animations = Vec::new();
    let mut props: NodeProps = Vec::new();
    let mut child_color = parent_color;
    if let Some(folded) = node.folded.as_mut() {
        let c: &mut Computed = &mut folded.computed;
        let t = c.transition;
        let inherits_color = folded.inherited.contains(&"color");
        // The values as the style asks for them, before the motion writes the shown ones.
        let fresh: Vec<(Field, Option<Value>)> = Field::ALL.iter().map(|&field| (field, field.get(c))).collect();
        for (field, fresh) in fresh {
            let Some(fresh) = fresh else { continue };
            let inherited = inherits_color && field == Field::Color;
            let prop = if inherited {
                // An inherited colour is the parent's shown colour and runs no transition of its own.
                let own = match fresh {
                    Value::Color(own) => own,
                    Value::Length(_) => unreachable!("the text colour is a colour"),
                };
                Prop { target: Value::Color(parent_color.unwrap_or(own)), run: None }
            } else {
                let before = previous.iter().find(|(f, _)| *f == field).map(|(_, p)| *p);
                animate(before, fresh, t, now, field, &mut animations)
            };
            if prop.run.is_some() || inherited {
                field.set(c, prop.shown(now));
            }
            props.push((field, prop));
        }
        if props.iter().any(|(_, p)| p.run.is_some()) {
            *running = true;
        }
        child_color = Some(c.color);
    }
    node.animations = animations;
    for (i, child) in node.children.iter_mut().enumerate() {
        visit(prev, child, &format!("{path}/{i}"), child_color, now, next, running);
    }
    next.insert(path.to_string(), props);
}

/// The state of one field after `now`: a first sight takes the target, a changed target starts a transition from the value
/// shown now (when the field is a colour, the node has the colour group and the transition has a duration), and a running
/// transition goes on until it ends. A running transition is listed in `out`.
fn animate(
    previous: Option<Prop>,
    target: Value,
    t: Transition,
    now: i64,
    field: Field,
    out: &mut Vec<Animation>,
) -> Prop {
    let Some(previous) = previous else {
        return Prop { target, run: None };
    };
    let run = if previous.target != target {
        if field.is_color() && t.groups & GROUP_COLORS != 0 && t.duration_ms > 0 {
            Some(Run {
                from: previous.shown(now),
                to: target,
                start_ms: now,
                duration_ms: t.duration_ms,
                easing: t.easing,
            })
        } else {
            None
        }
    } else {
        previous.run
    };
    let prop = Prop { target, run: run.filter(|run| now < run.end()) };
    if let Some(run) = prop.run {
        out.push(Animation {
            field,
            property: field.name(),
            from: run.from,
            to: run.to,
            progress: (run.fraction(now) * 1000.0).round() / 1000.0,
            kind: "transition",
        });
    }
    prop
}

/// Where an animation runs: a prop of the element, or the utility at an index of its `style` list (ADR 0068).
#[derive(Debug, Clone, PartialEq)]
pub enum Site {
    Prop(Rc<str>),
    StyleItem(usize),
}

/// What drives an animation: a spring, or a tween along an easing curve, with the parameters of its record (SPEC 13).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Driver {
    Spring { duration_ms: i64, bounce: f64 },
    Tween { duration_ms: i64, easing: Easing },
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
            } else {
                let rest = label.strip_prefix("$tween:")?;
                Some((site(rest)?, tween(value)))
            }
        })
        .collect()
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
    Driver::Spring { duration_ms: duration_ms(record), bounce: float(&record.field("bounce")).clamp(0.0, 0.99) }
}

/// The driver of a `Tween` record.
fn tween(record: &Owned) -> Driver {
    Driver::Tween { duration_ms: duration_ms(record), easing: easing(&record.field("easing")) }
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
    const LINEAR_200: Transition = Transition { groups: 1, duration_ms: 200, easing: Easing::Linear };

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
            hovered: false,
            pressed: false,
            folded: Some(folded),
            animations: Vec::new(),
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
        assert_eq!(Field::ALL.len(), 25);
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
    use kachel_rt::typeinfo::type_info;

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
            vec![(Site::Prop(label("width")), Driver::Spring { duration_ms: 500, bounce: 0.15 })]
        );
    }

    #[test]
    fn a_style_index_is_the_site_of_a_tween() {
        let props = vec![(label("$tween:style:2"), tween_record(200))];
        assert_eq!(
            drivers(&props),
            vec![(Site::StyleItem(2), Driver::Tween { duration_ms: 200, easing: Easing::Default })]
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
                (Site::Prop(label("width")), Driver::Spring { duration_ms: 0, bounce: 0.99 }),
                (Site::Prop(label("height")), Driver::Spring { duration_ms: 300, bounce: 0.0 }),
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
}
