# 0081: A text that does not fit ends in an ellipsis

Date: 2026-12-23 · Status: proposed (decided by Claude, for review). Part of M7 (#180, M7-15).

## Context
A window title in a taskbar button is often longer than the button. Until now such a line ran out of its box. The
shaper, cosmic-text 0.19, can cut a line with `Ellipsize`, and with `Wrap::None` it cuts to the width it is given.

## Decision
1. **No new property.** A `Text` whose line is more than 1 px wider than its content box (its box without padding) is
   cut to that box and drawn with its end replaced by "…". Every other text is shaped as before, with no width set, so
   no existing picture changes.
2. **The box is narrowed by what exists.** `width`, `max_width`, or `min_width = 0px` with `shrink = 1` in a `Row`
   (with `grow = 1` too) give the box; no new prop.
3. **The width travels with the text command.** Layout measures the line and keeps it on the node (`Node::line_w`,
   the taffy leaf's context); `Node::cut` holds the content width when the line is cut. The paint command
   `Command::Text` has `width`; it is part of its equality and of the key of the shaped text (`ShapedTexts`). Scene
   JSON: `computed.ellipsis = true` on a cut text, absent otherwise. `props.text` stays the whole text.
4. **The face of the ellipsis.** cosmic-text draws the "…" in the attributes of the
   first span, so it is drawn in the face of the text's first piece. A face without U+2026 gives three periods ("..."),
   which cosmic-text adds itself. A box too narrow for the ellipsis draws no glyph: cosmic-text would keep one glyph
   wider than the box, so such a run is emptied.

## Why no property
A text that leaves its box is never what a shell wants, so the cut is the one behaviour, with no switch to set. A
property can be added later, if a text that overflows is ever wanted.

## Not decided
- Where the cut goes: the start or the middle of a line is not offered; only the end is cut.
- Wrapping: texts are never wrapped (`Wrap::None`), so a cut to several lines is not decided.
- Whether the "…" should come from the bundled font when the first piece lacks U+2026: not decided; point 4 takes the
  face of the first piece.
