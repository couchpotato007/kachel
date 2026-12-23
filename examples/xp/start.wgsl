struct Params {
    top: vec4f,
    bottom: vec4f,
    corner: f32,
}

// The start button: a vertical gradient with a light upper edge. Only the right corners are rounded, by `corner`; the
// shape is the coverage of the rounded box, so the pixels outside it are transparent.
fn paint(in: Input, p: Params) -> vec4f {
    let half = in.size * 0.5;
    let c = in.pos - half;
    let r = select(0.0, p.corner, c.x > 0.0);
    let q = abs(c) - half + vec2f(r, r);
    let d = length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
    let cover = clamp(0.5 - d, 0.0, 1.0);
    var col = mix(p.top, p.bottom, in.pos.y / in.size.y);
    if (in.pos.y < 1.0) {
        col = mix(col, vec4f(1.0, 1.0, 1.0, 1.0), 0.35);
    }
    return col * cover;
}
