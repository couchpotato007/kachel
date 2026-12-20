//! The `style` property of the built-in elements (ADR 0033, M4 ticket #91). The list of utilities of an element is folded,
//! in order (later wins), into the computed values that layout and paint use; the old style props (`padding`, `spacing`,
//! `background`, `color`) are the start values. The scene JSON shows the utilities as written, each with `overridden`
//! when a later one wins, and the computed values.

use std::rc::Rc;

use kachel_ir::Owned;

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
    /// An `int` (`s.font_weight(500)`, `s.opacity(50)`).
    Int,
    /// No payload: the utility is a constant of the package (`s.grow`, `s.justify_between`).
    None,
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

/// The main-axis alignment of a flex container (`s.justify_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Justify {
    Start,
    Center,
    End,
    Between,
}

/// The computed values of an element with no style: nothing is padded, margined or colored, and it is not sized. The
/// flex factors are the defaults of taffy (no grow, shrink 1), which is what an element without a style gets.
pub const NONE: Computed = Computed {
    padding: [0.0; 4],
    margin: [0.0; 4],
    gap: 0.0,
    background: [0; 4],
    color: [0; 4],
    justify: Justify::Start,
    items: Align::Start,
    grow: 0.0,
    shrink: 1.0,
    width: None,
    height: None,
    min_width: None,
    min_height: None,
    max_width: None,
    max_height: None,
};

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
    pub grow: f32,
    pub shrink: f32,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub min_width: Option<f32>,
    pub min_height: Option<f32>,
    pub max_width: Option<f32>,
    pub max_height: Option<f32>,
}

/// One entry of the list as the scene shows it: the utility as written, and whether a later entry overrides all it writes.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub variant: &'static str,
    pub written: String,
    pub overridden: bool,
}

/// The folded style of one element: its entries, and the computed values.
#[derive(Debug, Clone, PartialEq)]
pub struct Folded {
    pub entries: Vec<Entry>,
    pub computed: Computed,
}

// The fields a utility writes, as bits: the padding sides (top, right, bottom, left), the margin sides in the same order
// shifted by four, then the gap, the background, the color, the main-axis and cross-axis alignment, the grow and shrink
// factors, and the width, height and their minimum and maximum. The M4-06 fields follow (the borders, the radius, the
// text size, the font weight, the opacity).
const SIDE_TOP: u32 = 1;
const SIDE_RIGHT: u32 = 2;
const SIDE_BOTTOM: u32 = 4;
const SIDE_LEFT: u32 = 8;
const MARGIN_SHIFT: u32 = 4;
const GAP: u32 = 1 << 8;
const BACKGROUND: u32 = 1 << 9;
const COLOR: u32 = 1 << 10;
const JUSTIFY: u32 = 1 << 11;
const ITEMS: u32 = 1 << 12;
const GROW: u32 = 1 << 13;
const SHRINK: u32 = 1 << 14;
const WIDTH: u32 = 1 << 15;
const HEIGHT: u32 = 1 << 16;
const MIN_WIDTH: u32 = 1 << 17;
const MIN_HEIGHT: u32 = 1 << 18;
const MAX_WIDTH: u32 = 1 << 19;
const MAX_HEIGHT: u32 = 1 << 20;
const BORDER_TOP: u32 = 1 << 21;
const BORDER_RIGHT: u32 = 1 << 22;
const BORDER_BOTTOM: u32 = 1 << 23;
const BORDER_LEFT: u32 = 1 << 24;
const BORDER_COLOR: u32 = 1 << 25;
const RADIUS: u32 = 1 << 26;
const TEXT_SIZE: u32 = 1 << 27;
const FONT_WEIGHT: u32 = 1 << 28;
const OPACITY: u32 = 1 << 29;

/// The fields a utility writes, by its written name: `p` all sides, `px` left and right, `pt` the top, and likewise for
/// the margin `m*`; `gap`, `bg` and `fg`; the alignments, grow and shrink; the sizes; the borders (`border` all sides,
/// `border_x` left and right, `border_t` the top, ...); `border_color`; `rounded`; `text`; `font_weight`; `opacity`.
fn writes(written: &str) -> u32 {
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

/// Folds the utilities in order into `start` (later wins), and marks each entry that a later one fully overrides.
pub fn fold(start: Computed, applied: &[Applied]) -> Folded {
    let masks: Vec<u32> = applied.iter().map(|a| writes(a.spec.written)).collect();
    let mut computed = start;
    for a in applied {
        apply(&mut computed, a);
    }
    let entries = applied
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let later = masks[i + 1..].iter().fold(0, |acc, m| acc | m);
            Entry { variant: a.spec.variant, written: a.written(), overridden: masks[i] & !later == 0 }
        })
        .collect();
    Folded { entries, computed }
}

/// Writes one utility into the computed values.
fn apply(c: &mut Computed, a: &Applied) {
    let mask = writes(a.spec.written);
    match a.value {
        Value::Color(color) => {
            if mask & BACKGROUND != 0 {
                c.background = color;
            }
            if mask & COLOR != 0 {
                c.color = color;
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
            "grow" => c.grow = 1.0,
            "grow_0" => c.grow = 0.0,
            "shrink" => c.shrink = 1.0,
            "shrink_0" => c.shrink = 0.0,
            other => unreachable!("`{other}` is not a constant utility"),
        },
        // The M4-06 fields are written in M4-06 (below); the int and border utilities are not yet folded.
        Value::Int(_) => {}
        Value::Steps(_) | Value::Pixels(_) => {
            let amount = a.amount();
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
        }
    }
}

/// The utilities of a `style` value (a list of `Style`), in order. A value that is not a known utility is skipped.
pub fn applied_of(list: &Owned) -> Vec<Applied> {
    (0..list.array_len()).filter_map(|i| applied_one(&list.element(i))).collect()
}

fn applied_one(value: &Owned) -> Option<Applied> {
    let spec = *UTILITIES.get(value.tag() as usize)?;
    if spec.payload == Payload::None {
        return Some(Applied { spec, value: Value::Unit });
    }
    let arg = value.payload().into_iter().next()?;
    let value = match spec.payload {
        Payload::None => unreachable!("handled above"),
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
    };
    Some(Applied { spec, value })
}

/// The start values of an element: its old style props (SPEC 10.1), before the utilities of its `style` list. The
/// alignment is the old `align` prop, the flex factors are what the layout passed to taffy before M4-05 (grow 0,
/// shrink 1), and the sizes are the old `width` and `height` props.
fn start(kind: &Kind, props: &[(Rc<str>, Owned)]) -> Option<Computed> {
    const NONE: [u8; 4] = [0, 0, 0, 0];
    let all = |x: f32| [x, x, x, x];
    let plain = |padding: f32, gap: f32, background: [u8; 4], color: [u8; 4], items: Align| Computed {
        padding: all(padding),
        margin: [0.0; 4],
        gap,
        background,
        color,
        justify: Justify::Start,
        items,
        grow: 0.0,
        shrink: 1.0,
        width: crate::opt_length(props, "width"),
        height: crate::opt_length(props, "height"),
        min_width: None,
        min_height: None,
        max_width: None,
        max_height: None,
    };
    match kind {
        Kind::Text { color, .. } => Some(plain(0.0, 0.0, NONE, *color, Align::Start)),
        Kind::Row { spacing, padding, align } | Kind::Column { spacing, padding, align } => {
            Some(plain(*padding, *spacing, NONE, NONE, *align))
        }
        Kind::Box { padding, background, align, .. } => Some(plain(*padding, 0.0, *background, NONE, *align)),
        Kind::Button { padding, background, color, .. } => {
            Some(plain(*padding, 0.0, *background, *color, Align::Start))
        }
        Kind::Component { .. } | Kind::Error { .. } => None,
    }
}

/// The folded style of a built-in element, or `None` for a component and an error node, which have none.
pub fn of(node: &Node) -> Option<Folded> {
    let start = start(&node.kind, &node.props)?;
    let applied = match node.props.iter().find(|(label, _)| &**label == "style") {
        Some((_, list)) => applied_of(list),
        None => Vec::new(),
    };
    Some(fold(start, &applied))
}

/// Whether the list of a folded style has a background utility (`bg`), which replaces a button's active background.
pub fn has_background(folded: &Folded) -> bool {
    folded.entries.iter().any(|e| e.variant == "Bg")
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
    #[test]
    fn table_matches_the_style_enum_and_its_functions() {
        let (variants, functions) = source_variants_and_functions();
        let table: Vec<&str> = UTILITIES.iter().map(|s| s.variant).collect();
        assert_eq!(table, variants, "the table must list the variants of `Style` in order");
        for spec in UTILITIES {
            assert!(
                functions.iter().any(|f| f == spec.written || *f == format!("{}_px", spec.written)),
                "`{}` is not a function of kachel/style",
                spec.written
            );
            for (name, _) in spec.named {
                assert!(functions.iter().any(|f| f == name), "`{name}` is not a constant of kachel/style");
            }
        }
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
        let f = fold(EMPTY, &[app("p", steps(2))]);
        assert_eq!(f.computed.padding, [8.0, 8.0, 8.0, 8.0]);
        assert_eq!(f.entries[0].written, "p(2)");
        assert!(!f.entries[0].overridden);
    }

    /// Later wins: `[s.p(1), s.p(3)]` is 12px, and the first entry is overridden.
    #[test]
    fn later_wins_and_the_earlier_full_write_is_overridden() {
        let f = fold(EMPTY, &[app("p", steps(1)), app("p", steps(3))]);
        assert_eq!(f.computed.padding, [12.0; 4]);
        assert_eq!(f.entries.iter().map(|e| e.overridden).collect::<Vec<_>>(), vec![true, false]);
    }

    /// `[s.px(1), s.p(2)]`: `px` writes left and right, `p` writes them again, so `px` is overridden.
    #[test]
    fn a_partial_write_is_overridden_only_when_all_its_sides_are_written_again() {
        let f = fold(EMPTY, &[app("px", steps(1)), app("p", steps(2))]);
        assert_eq!(f.computed.padding, [8.0; 4]);
        assert_eq!(f.entries.iter().map(|e| e.overridden).collect::<Vec<_>>(), vec![true, false]);
        // `[s.pt(1), s.px(2)]`: the top is not written again, so `pt` stays.
        let g = fold(EMPTY, &[app("pt", steps(1)), app("px", steps(2))]);
        assert_eq!(g.computed.padding, [4.0, 8.0, 0.0, 8.0]);
        assert!(!g.entries[0].overridden);
    }

    /// A free length is in pixels, and the margin is a separate field.
    #[test]
    fn free_lengths_and_margins() {
        let f = fold(EMPTY, &[app("p", Value::Pixels(7.0)), app("mt", steps(2))]);
        assert_eq!(f.computed.padding, [7.0; 4]);
        assert_eq!(f.computed.margin, [8.0, 0.0, 0.0, 0.0]);
        assert_eq!(f.entries[0].written, "p_px(7px)");
    }

    /// `gap` sets the gap; `bg` and `fg` set the colors.
    #[test]
    fn gap_and_colors() {
        let red = [0xef, 0x44, 0x44, 0xff];
        let f =
            fold(EMPTY, &[app("gap", steps(1)), app("bg", Value::Color(red)), app("fg", Value::Color([1, 2, 3, 4]))]);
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
        let f = fold(NONE, &[unit("justify_start"), unit("justify_between"), unit("items_end")]);
        assert_eq!(f.computed.justify, Justify::Between);
        assert_eq!(f.computed.items, Align::End);
        assert_eq!(f.entries.iter().map(|e| e.overridden).collect::<Vec<_>>(), vec![true, false, false]);
        assert_eq!(f.entries[2].written, "items_end");
    }

    /// `grow` and `shrink` set the factors to 1 and `_0` to 0; the start values are taffy's defaults (no grow, shrink 1).
    #[test]
    fn grow_and_shrink_factors() {
        let start = fold(NONE, &[]);
        assert_eq!((start.computed.grow, start.computed.shrink), (0.0, 1.0));
        let f = fold(NONE, &[unit("grow"), unit("grow_0"), unit("shrink_0")]);
        assert_eq!((f.computed.grow, f.computed.shrink), (0.0, 0.0));
        assert!(f.entries[0].overridden && !f.entries[1].overridden);
    }

    /// Sizes are logical pixels: `w(4)` is 16px, `min_w_px` a free length. `min_w` writes the minimum width only, and
    /// not the margin although its name starts with `m`.
    #[test]
    fn sizes_are_written_and_do_not_touch_the_margin() {
        let f = fold(NONE, &[app("w", steps(4)), app("min_w", Value::Pixels(50.0)), app("max_h", steps(2))]);
        assert_eq!(f.computed.width, Some(16.0));
        assert_eq!(f.computed.min_width, Some(50.0));
        assert_eq!(f.computed.max_height, Some(8.0));
        assert_eq!((f.computed.height, f.computed.min_height, f.computed.max_width), (None, None, None));
        assert_eq!(f.computed.margin, [0.0; 4]);
        assert_eq!(f.entries[1].written, "min_w_px(50px)");
        let g = fold(NONE, &[app("min_w", steps(2))]);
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
}
