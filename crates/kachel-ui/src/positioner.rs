//! The positioner of a popup (#118): where a popup sits next to its anchor, with the rules of `xdg_positioner`. A popup
//! that would leave its output flips to the opposite side of its anchor on the main axis, and slides along the cross axis
//! to stay inside. The headless backend uses these rules, so its positions are those of the compositor.

use crate::{Align, Bounds, Placement, Position};

/// Where a panel of `size` sits in `area`, as its top left corner in the coordinates `area` is in (#120). `area` is the
/// output, or, when its size is not known, the rectangle of the parent surface (ADR 0072). A panel at a left or right place
/// keeps `margin` from that edge, one at a top or bottom place keeps it from that edge; a place in the middle of an axis is
/// centred on it and ignores `margin`.
pub fn place_panel(position: Position, margin: f32, size: (f32, f32), area: Bounds) -> (f32, f32) {
    let (w, h) = size;
    let x = match position {
        Position::TopLeft | Position::MiddleLeft | Position::BottomLeft => area.x + margin,
        Position::TopCenter | Position::Middle | Position::BottomCenter => area.x + (area.w - w) / 2.0,
        Position::TopRight | Position::MiddleRight | Position::BottomRight => area.x + area.w - w - margin,
    };
    let y = match position {
        Position::TopLeft | Position::TopCenter | Position::TopRight => area.y + margin,
        Position::MiddleLeft | Position::Middle | Position::MiddleRight => area.y + (area.h - h) / 2.0,
        Position::BottomLeft | Position::BottomCenter | Position::BottomRight => area.y + area.h - h - margin,
    };
    (x, y)
}

/// Where a popup of `size` sits, as its top left corner in the coordinates of its parent surface. `anchor` is the
/// rectangle of the element it is anchored to, `offset` the gap between them (logical px) and `bounds` the output's
/// rectangle in the same coordinates.
///
/// The placement is taken as given, then constraint adjustment runs: a flip on the main axis when the popup leaves
/// `bounds` there (the opposite placement, unless that leaves `bounds` too), then a slide on the cross axis into `bounds`
/// (aligned to its start edge when the popup is wider or taller than `bounds`).
pub fn place(
    anchor: Bounds,
    size: (f32, f32),
    placement: Placement,
    align: Align,
    offset: f32,
    bounds: Bounds,
) -> (f32, f32) {
    let first = raw(anchor, size, placement, align, offset);
    let flipped = raw(anchor, size, opposite(placement), align, offset);
    // The opposite placement has the same main axis, so the flip test is on that axis for both.
    let flip = leaves_main(first, size, placement, bounds) && !leaves_main(flipped, size, placement, bounds);
    let (mut x, mut y) = if flip { flipped } else { first };
    // The slide runs on the cross axis: x for a popup above or below its anchor, y for one beside it. A flip keeps it.
    match placement {
        Placement::Below | Placement::Above => x = slide(x, size.0, bounds.x, bounds.w),
        Placement::Left | Placement::Right => y = slide(y, size.1, bounds.y, bounds.h),
    }
    (x, y)
}

/// The top left corner of a popup at `placement`, before constraint adjustment.
fn raw(anchor: Bounds, size: (f32, f32), placement: Placement, align: Align, offset: f32) -> (f32, f32) {
    let (w, h) = size;
    match placement {
        Placement::Below => (cross(anchor.x, anchor.w, w, align), anchor.y + anchor.h + offset),
        Placement::Above => (cross(anchor.x, anchor.w, w, align), anchor.y - offset - h),
        Placement::Right => (anchor.x + anchor.w + offset, cross(anchor.y, anchor.h, h, align)),
        Placement::Left => (anchor.x - offset - w, cross(anchor.y, anchor.h, h, align)),
    }
}

/// The start of a popup of `size` along the cross axis, aligned to an anchor that starts at `start` with `length`. `Stretch`
/// (written only on `self_*`) is the start, as it is for a popup.
fn cross(start: f32, length: f32, size: f32, align: Align) -> f32 {
    match align {
        Align::Start | Align::Stretch => start,
        Align::Center => start + (length - size) / 2.0,
        Align::End => start + length - size,
    }
}

fn opposite(placement: Placement) -> Placement {
    match placement {
        Placement::Below => Placement::Above,
        Placement::Above => Placement::Below,
        Placement::Left => Placement::Right,
        Placement::Right => Placement::Left,
    }
}

/// Whether the popup at `corner` with `placement` leaves `bounds` on the main axis of that placement.
fn leaves_main(corner: (f32, f32), size: (f32, f32), placement: Placement, bounds: Bounds) -> bool {
    match placement {
        Placement::Below | Placement::Above => corner.1 < bounds.y || corner.1 + size.1 > bounds.y + bounds.h,
        Placement::Left | Placement::Right => corner.0 < bounds.x || corner.0 + size.0 > bounds.x + bounds.w,
    }
}

/// The start of a popup of `length` along an axis that `bounds` covers from `start` with `span`: moved into the span, or
/// to its start when it is longer than the span.
fn slide(at: f32, length: f32, start: f32, span: f32) -> f32 {
    if length > span {
        start
    } else {
        at.clamp(start, start + span - length)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An output of 1000 x 600, and an anchor (a 100 x 20 element at (400, 300)) well inside it.
    const OUTPUT: Bounds = Bounds { x: 0.0, y: 0.0, w: 1000.0, h: 600.0 };
    const ANCHOR: Bounds = Bounds { x: 400.0, y: 300.0, w: 100.0, h: 20.0 };

    fn at(
        placement: Placement,
        align: Align,
        offset: f32,
        anchor: Bounds,
        size: (f32, f32),
        bounds: Bounds,
    ) -> (f32, f32) {
        place(anchor, size, placement, align, offset, bounds)
    }

    #[test]
    fn below_sits_under_the_anchor_plus_offset() {
        // The popup is 50 x 30; Start aligns its left edge with the anchor, Center centres it, End aligns the right edges.
        assert_eq!(at(Placement::Below, Align::Start, 4.0, ANCHOR, (50.0, 30.0), OUTPUT), (400.0, 324.0));
        assert_eq!(at(Placement::Below, Align::Center, 4.0, ANCHOR, (50.0, 30.0), OUTPUT), (425.0, 324.0));
        assert_eq!(at(Placement::Below, Align::End, 4.0, ANCHOR, (50.0, 30.0), OUTPUT), (450.0, 324.0));
    }

    #[test]
    fn above_sits_over_the_anchor_minus_offset_and_height() {
        assert_eq!(at(Placement::Above, Align::Start, 4.0, ANCHOR, (50.0, 30.0), OUTPUT), (400.0, 266.0));
    }

    #[test]
    fn right_and_left_sit_beside_the_anchor() {
        // Right: x = anchor right + offset = 500 + 4. Cross axis: Center centres the 30 px height on the 20 px anchor.
        assert_eq!(at(Placement::Right, Align::Center, 4.0, ANCHOR, (50.0, 30.0), OUTPUT), (504.0, 295.0));
        // Left: x = anchor left - offset - width = 400 - 4 - 50.
        assert_eq!(at(Placement::Left, Align::Start, 4.0, ANCHOR, (50.0, 30.0), OUTPUT), (346.0, 300.0));
        assert_eq!(at(Placement::Left, Align::End, 4.0, ANCHOR, (50.0, 30.0), OUTPUT), (346.0, 290.0));
    }

    #[test]
    fn below_at_the_bottom_edge_flips_above() {
        // An anchor at the bottom of a 600 px output: Below would start at 620 and leave, so it flips above.
        let low = Bounds { x: 400.0, y: 580.0, w: 100.0, h: 20.0 };
        assert_eq!(at(Placement::Below, Align::Start, 0.0, low, (50.0, 30.0), OUTPUT), (400.0, 550.0));
    }

    #[test]
    fn a_flip_that_leaves_too_is_not_taken() {
        // The output is only 40 px high: neither side fits a 30 px popup next to a 20 px anchor at y 10 fits, so the
        // original placement stays (Below, starting at y 30).
        let short = Bounds { x: 0.0, y: 0.0, w: 1000.0, h: 40.0 };
        let anchor = Bounds { x: 400.0, y: 10.0, w: 100.0, h: 20.0 };
        assert_eq!(at(Placement::Below, Align::Start, 0.0, anchor, (50.0, 30.0), short), (400.0, 30.0));
    }

    #[test]
    fn right_at_the_right_edge_flips_left() {
        let edge = Bounds { x: 960.0, y: 300.0, w: 30.0, h: 20.0 };
        assert_eq!(at(Placement::Right, Align::Start, 0.0, edge, (50.0, 30.0), OUTPUT), (910.0, 300.0));
    }

    #[test]
    fn a_popup_at_the_right_edge_slides_left() {
        // Below, centred on an anchor whose centre is at 990: x would be 965 and the popup would end at 1015.
        let edge = Bounds { x: 940.0, y: 300.0, w: 100.0, h: 20.0 };
        assert_eq!(at(Placement::Below, Align::Center, 0.0, edge, (50.0, 30.0), OUTPUT), (950.0, 320.0));
    }

    #[test]
    fn a_popup_at_the_left_edge_slides_right() {
        let edge = Bounds { x: 0.0, y: 300.0, w: 20.0, h: 20.0 };
        assert_eq!(at(Placement::Below, Align::Center, 0.0, edge, (50.0, 30.0), OUTPUT), (0.0, 320.0));
        let left = Bounds { x: 0.0, y: 300.0, w: 10.0, h: 20.0 };
        assert_eq!(at(Placement::Below, Align::End, 0.0, left, (50.0, 30.0), OUTPUT), (0.0, 320.0));
    }

    #[test]
    fn a_popup_wider_than_the_output_aligns_to_its_start_edge() {
        let narrow = Bounds { x: 100.0, y: 0.0, w: 80.0, h: 600.0 };
        assert_eq!(at(Placement::Below, Align::End, 0.0, ANCHOR, (120.0, 30.0), narrow), (100.0, 320.0));
    }

    #[test]
    fn a_left_popup_at_the_top_edge_slides_down() {
        let top = Bounds { x: 400.0, y: 0.0, w: 100.0, h: 20.0 };
        assert_eq!(at(Placement::Left, Align::Start, 0.0, top, (50.0, 30.0), OUTPUT), (350.0, 0.0));
    }

    #[test]
    fn bounds_are_in_the_parent_surface_coordinates() {
        // A bar whose surface sits at y 580 of a 600 px output: the output is at y -580 in the bar's coordinates, so a
        // popup Below a button at the bar's top flips above the bar's top rather than leaving the output.
        let button = Bounds { x: 900.0, y: 0.0, w: 50.0, h: 20.0 };
        let output_in_bar = Bounds { x: 0.0, y: -580.0, w: 1000.0, h: 600.0 };
        assert_eq!(at(Placement::Below, Align::Center, 0.0, button, (80.0, 300.0), output_in_bar), (885.0, -300.0));
    }

    #[test]
    fn a_panel_sits_at_each_of_the_nine_places() {
        // An output of 1000 x 600 and a panel of 100 x 50 with a margin of 8: corners and edges keep the margin, the
        // middles are centred on their axis (the margin does not apply there).
        let size = (100.0, 50.0);
        let at = |position| place_panel(position, 8.0, size, OUTPUT);
        assert_eq!(at(Position::TopLeft), (8.0, 8.0));
        assert_eq!(at(Position::TopCenter), (450.0, 8.0));
        assert_eq!(at(Position::TopRight), (892.0, 8.0));
        assert_eq!(at(Position::MiddleLeft), (8.0, 275.0));
        assert_eq!(at(Position::Middle), (450.0, 275.0));
        assert_eq!(at(Position::MiddleRight), (892.0, 275.0));
        assert_eq!(at(Position::BottomLeft), (8.0, 542.0));
        assert_eq!(at(Position::BottomCenter), (450.0, 542.0));
        assert_eq!(at(Position::BottomRight), (892.0, 542.0));
    }

    #[test]
    fn a_panel_without_the_output_size_sits_in_the_parent_rectangle() {
        // The output's size is not known: the parent surface's rectangle (at (100, 50) of the output, 400 x 200) is the area.
        // A top left panel keeps its margin from that rectangle's corner, in output coordinates.
        let parent = Bounds { x: 100.0, y: 50.0, w: 400.0, h: 200.0 };
        assert_eq!(place_panel(Position::TopLeft, 8.0, (100.0, 50.0), parent), (108.0, 58.0));
        assert_eq!(place_panel(Position::BottomRight, 8.0, (100.0, 50.0), parent), (392.0, 192.0));
    }
}
