// The effect of the start menu (#181): the picture is revealed from its bottom edge upwards, through a soft edge 24 px
// high, and rises by 12 px while it appears. `amount` runs from 0 (hidden, 12 px lower) to 1, where the picture is the
// element's own: the edge is above the box, and the offset is 0. The box is the panel's, clear padding and shadow
// included.
struct Params {
    amount: f32,
}

fn effect(in: Input, p: Params) -> vec4f {
    let a = clamp(p.amount, 0.0, 1.0);
    // The edge's line: at the bottom of the box for amount 0, 48 px above its top for amount 1, so that every pixel is
    // revealed at amount 1.
    let line = (in.size.y + 48.0) * (1.0 - a) - 48.0;
    let reveal = clamp((in.pos.y - line) / 24.0, 0.0, 1.0);
    // The picture is 12 px lower at the start: the pixel at `pos` shows the picture at `pos - rise`.
    let rise = 12.0 * (1.0 - a);
    return content(in.pos - vec2f(0.0, rise)) * reveal;
}
