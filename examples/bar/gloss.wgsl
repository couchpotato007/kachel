struct Params {
    strength: f32,
    tint: vec4f,
}

// A faint highlight from the top edge of the bar, fading to nothing half-way down (ADR 0079).
fn paint(in: Input, p: Params) -> vec4f {
    let top = clamp(1.0 - 2.0 * in.pos.y / in.size.y, 0.0, 1.0);
    return p.tint * (p.strength * top);
}
