struct Params {
    strength: f32,
    tint: vec4f,
}

// A faint highlight from the top edge of the bar, fading to nothing half-way down (ADR 0079). It brightens near the
// pointer: the bar draws again when the pointer moves over it, and not otherwise.
fn paint(in: Input, p: Params) -> vec4f {
    let top = clamp(1.0 - 2.0 * in.pos.y / in.size.y, 0.0, 1.0);
    let near = 1.0 - clamp(distance(in.pos, in.pointer) / 120.0, 0.0, 1.0);
    return p.tint * (p.strength * top * (1.0 + near));
}
