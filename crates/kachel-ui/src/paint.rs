//! The paint stack of an element's box (M6, ADR 0076): the `paint` prop, a list of the prelude enum `Paint`. It is read by
//! tag, as `Style` is (`style.rs`). The paints are drawn in the box from the first to the last; they take no room in the
//! layout.

use std::rc::Rc;

use kachel_ir::Owned;

/// One paint of a box, as the UI draws it. The order of the variants is the order of the prelude's `Paint`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaintItem {
    /// `Fill(c)`: the box filled with the color `c`, as RGBA bytes.
    Fill([u8; 4]),
}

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

/// One `Paint` value, read by its tag: `Fill` is tag 0 and its payload is the color word (as `style.rs` reads `Bg`).
fn paint_one(value: &Owned) -> Option<PaintItem> {
    match value.tag() {
        0 => {
            let arg = value.payload().into_iter().next()?;
            Some(PaintItem::Fill((arg.words()[0] as u32).to_le_bytes()))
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
        assert_eq!(variants, ["Fill"], "the paint arms of `paint_one` must match the variants of `Paint`");
    }
}
