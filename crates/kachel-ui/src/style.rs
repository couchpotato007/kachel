//! The `style` property of the built-in elements (ADR 0033, M4 ticket #91). The list of utilities of an element is folded,
//! in order (later wins), into the computed values that layout and paint use; the old style props (`padding`, `spacing`,
//! `background`, `color`) are the start values. The scene JSON shows the utilities as written, each with `overridden`
//! when a later one wins, and the computed values.

use std::rc::Rc;

use kachel_ir::Owned;

use crate::{Align, Kind, Node};

/// What the payload of a utility is: a spacing `Size` (a step or a free length), or a `Color`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Payload {
    /// A spacing `Size` or a sizing `Size` (a step or a free length).
    Size,
    /// A `Color`.
    Color,
    /// No payload: the utility is a constant of the package (`s.grow`, `s.justify_between`).
    None,
}

/// One utility of `kachel/style`: its variant of `Style`, the name of its function (the written name) and its payload.
/// The table `UTILITIES` is in the order of the variants of `Style`: the UI reads a value by its tag (ADR 0033).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spec {
    pub variant: &'static str,
    pub written: &'static str,
    pub payload: Payload,
}

/// The utilities of `kachel/style` in the order of the variants of `Style`. A unit test checks the table against the
/// source of the package.
pub const UTILITIES: &[Spec] = &[
    Spec { variant: "P", written: "p", payload: Payload::Size },
    Spec { variant: "Px", written: "px", payload: Payload::Size },
    Spec { variant: "Py", written: "py", payload: Payload::Size },
    Spec { variant: "Pt", written: "pt", payload: Payload::Size },
    Spec { variant: "Pr", written: "pr", payload: Payload::Size },
    Spec { variant: "Pb", written: "pb", payload: Payload::Size },
    Spec { variant: "Pl", written: "pl", payload: Payload::Size },
    Spec { variant: "M", written: "m", payload: Payload::Size },
    Spec { variant: "Mx", written: "mx", payload: Payload::Size },
    Spec { variant: "My", written: "my", payload: Payload::Size },
    Spec { variant: "Mt", written: "mt", payload: Payload::Size },
    Spec { variant: "Mr", written: "mr", payload: Payload::Size },
    Spec { variant: "Mb", written: "mb", payload: Payload::Size },
    Spec { variant: "Ml", written: "ml", payload: Payload::Size },
    Spec { variant: "Gap", written: "gap", payload: Payload::Size },
    Spec { variant: "Bg", written: "bg", payload: Payload::Color },
    Spec { variant: "Fg", written: "fg", payload: Payload::Color },
    Spec { variant: "JustifyStart", written: "justify_start", payload: Payload::None },
    Spec { variant: "JustifyCenter", written: "justify_center", payload: Payload::None },
    Spec { variant: "JustifyEnd", written: "justify_end", payload: Payload::None },
    Spec { variant: "JustifyBetween", written: "justify_between", payload: Payload::None },
    Spec { variant: "ItemsStart", written: "items_start", payload: Payload::None },
    Spec { variant: "ItemsCenter", written: "items_center", payload: Payload::None },
    Spec { variant: "ItemsEnd", written: "items_end", payload: Payload::None },
    Spec { variant: "Grow", written: "grow", payload: Payload::None },
    Spec { variant: "Grow0", written: "grow_0", payload: Payload::None },
    Spec { variant: "Shrink", written: "shrink", payload: Payload::None },
    Spec { variant: "Shrink0", written: "shrink_0", payload: Payload::None },
    Spec { variant: "W", written: "w", payload: Payload::Size },
    Spec { variant: "H", written: "h", payload: Payload::Size },
    Spec { variant: "MinW", written: "min_w", payload: Payload::Size },
    Spec { variant: "MinH", written: "min_h", payload: Payload::Size },
    Spec { variant: "MaxW", written: "max_w", payload: Payload::Size },
    Spec { variant: "MaxH", written: "max_h", payload: Payload::Size },
];

/// The value of a utility: a step of the 4px scale, a free length in logical pixels, a color, or nothing (a constant
/// utility such as `grow`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    Steps(i64),
    Pixels(f32),
    Color([u8; 4]),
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
// factors, and the width, height and their minimum and maximum.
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

/// The fields a utility writes, by its written name: `p` all sides, `px` left and right, `pt` the top, and likewise for
/// the margin `m*`; `gap`, `bg` and `fg`; the alignments, grow and shrink; the sizes.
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

impl Applied {
    /// The utility as the scene writes it: `p(2)` for a step, `p_px(7px)` for a free length, `bg(#1e293bff)` for a color.
    pub fn written(&self) -> String {
        match self.value {
            Value::Steps(n) => format!("{}({n})", self.spec.written),
            Value::Pixels(x) => format!("{}_px({x}px)", self.spec.written),
            Value::Color([r, g, b, a]) => format!("{}(#{r:02x}{g:02x}{b:02x}{a:02x})", self.spec.written),
            Value::Unit => self.spec.written.to_string(),
        }
    }

    /// The amount of a spacing or size utility in logical pixels: a step is 4px.
    fn amount(&self) -> f32 {
        match self.value {
            Value::Steps(n) => n as f32 * 4.0,
            Value::Pixels(x) => x,
            Value::Color(_) | Value::Unit => unreachable!("a color or constant utility has no amount"),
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

    /// The variants of `pub enum Style` in the package source, in order, and the names of its `pub fn`s.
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

    /// The table has the variants of `Style` in order, and every one of its written names is a function of the package.
    #[test]
    fn table_matches_the_style_enum_and_its_functions() {
        let (variants, functions) = source_variants_and_functions();
        let table: Vec<&str> = UTILITIES.iter().map(|s| s.variant).collect();
        assert_eq!(table, variants, "the table must list the variants of `Style` in order");
        for spec in UTILITIES {
            assert!(
                functions.iter().any(|f| f == spec.written),
                "`{}` is not a function of kachel/style",
                spec.written
            );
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
}
