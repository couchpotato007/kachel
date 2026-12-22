//! The paint stack of an element's box (M6, ADR 0076): the `paint` prop, a list of the prelude enum `Paint`. It is read by
//! tag, as `Style` is (`style.rs`). The paints are drawn in the box from the first to the last; they take no room in the
//! layout.

use std::rc::Rc;

use kachel_ir::Owned;

/// One paint of a box, as the UI draws it. The order of the variants is the order of the prelude's `Paint`.
#[derive(Debug, Clone, PartialEq)]
pub enum PaintItem {
    /// `Fill(c)`: the box filled with the color `c`, as RGBA bytes.
    Fill([u8; 4]),
    /// `Gradient(direction, stops)`: the renderer's direction (0 up, 1 up-right, ... 7 up-left, as
    /// `kachel_render::Painter::gradient`) and the colors, evenly spaced.
    Gradient { direction: u8, stops: Vec<[u8; 4]> },
    /// `Border(w, c)` and its one-sided forms: the widths `[top, right, bottom, left]` and the color.
    Border { widths: [f32; 4], color: [u8; 4] },
    /// `Shadow({x, y, blur, spread, color})`, outside the box.
    Shadow { x: f32, y: f32, blur: f32, spread: f32, color: [u8; 4] },
}

/// The renderer's direction of each variant of the prelude's `Direction`, in order: `Up` 0 -> 0, `Down` 1 -> 4, `ToLeft` 2 -> 6,
/// `ToRight` 3 -> 2, `ToTopLeft` 4 -> 7, `ToTopRight` 5 -> 1, `ToBottomLeft` 6 -> 5, `ToBottomRight` 7 -> 3.
const DIRECTIONS: [u8; 8] = [0, 4, 6, 2, 7, 1, 5, 3];

/// The paint stack of a node: the paints of its `paint` prop, in order, or none when the prop is absent.
pub fn of_props(props: &[(Rc<str>, Owned)]) -> Vec<PaintItem> {
    match props.iter().find(|(label, _)| &**label == "paint") {
        Some((_, list)) => paints(list),
        None => Vec::new(),
    }
}

/// The paints of a `[Paint]` value, in order. A value that is not a `Paint` is left out.
fn paints(list: &Owned) -> Vec<PaintItem> {
    (0..list.array_len()).filter_map(|i| paint_one(&list.element(i))).collect()
}

/// A `Length` payload as pixels.
fn length(value: &Owned) -> f32 {
    f64::from_bits(value.words()[0]) as f32
}

/// A `Color` payload as RGBA bytes.
fn color(value: &Owned) -> [u8; 4] {
    (value.words()[0] as u32).to_le_bytes()
}

/// One `Paint` value, read by its tag. The payloads are read as `Style` reads its values: a `Length` is its float bits, a
/// `Color` its word, a `Direction` its tag, a list its elements, a record its fields.
fn paint_one(value: &Owned) -> Option<PaintItem> {
    let payload = value.payload();
    match value.tag() {
        0 => Some(PaintItem::Fill(color(payload.first()?))),
        1 => {
            let direction = DIRECTIONS[payload.first()?.tag() as usize];
            let list = payload.get(1)?;
            let stops = (0..list.array_len()).map(|i| color(&list.element(i))).collect();
            Some(PaintItem::Gradient { direction, stops })
        }
        tag @ 2..=6 => {
            let width = length(payload.first()?).max(0.0);
            let color = color(payload.get(1)?);
            let widths = match tag {
                2 => [width; 4],
                3 => [width, 0.0, 0.0, 0.0],
                4 => [0.0, width, 0.0, 0.0],
                5 => [0.0, 0.0, width, 0.0],
                _ => [0.0, 0.0, 0.0, width],
            };
            Some(PaintItem::Border { widths, color })
        }
        7 => {
            let record = payload.first()?;
            Some(PaintItem::Shadow {
                x: length(&record.field("x")),
                y: length(&record.field("y")),
                blur: length(&record.field("blur")).max(0.0),
                spread: length(&record.field("spread")),
                color: color(&record.field("color")),
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    /// The source text of the prelude (the file the standard library embeds).
    fn prelude_source() -> &'static str {
        include_str!("../../kachel-std/std/prelude/prelude.kl")
    }

    /// The table of `PaintItem` follows the variants of `pub enum Paint` in the prelude, in order: a tag is an index into
    /// the variants, so a new variant needs a new arm here.
    #[test]
    fn table_matches_the_paint_enum_of_the_prelude() {
        let body = prelude_source()
            .split("pub enum Paint")
            .nth(1)
            .and_then(|rest| rest.split("\nend").next())
            .expect("the prelude declares `pub enum Paint`");
        let variants: Vec<&str> = body
            .lines()
            .skip(1)
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|l| l.split('(').next().unwrap_or(l))
            .collect();
        assert_eq!(
            variants,
            ["Fill", "Gradient", "Border", "BorderTop", "BorderRight", "BorderBottom", "BorderLeft", "Shadow"],
            "the paint arms of `paint_one` must match the variants of `Paint`"
        );
    }

    /// `DIRECTIONS` maps each variant of the prelude's `Direction`, in order, to the renderer's direction.
    #[test]
    fn directions_match_the_direction_enum_of_the_prelude() {
        let body = prelude_source()
            .split("pub enum Direction")
            .nth(1)
            .and_then(|rest| rest.split("\nend").next())
            .expect("the prelude declares `pub enum Direction`");
        let variants: Vec<&str> = body.lines().skip(1).map(str::trim).filter(|l| !l.is_empty()).collect();
        assert_eq!(
            variants,
            ["Up", "Down", "ToLeft", "ToRight", "ToTopLeft", "ToTopRight", "ToBottomLeft", "ToBottomRight"],
            "`DIRECTIONS` must follow the variants of `Direction`"
        );
        assert_eq!(super::DIRECTIONS, [0, 4, 6, 2, 7, 1, 5, 3]);
    }
}
