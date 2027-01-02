struct Params {
    strength: f32,
    tint: vec4f,
}

// A highlight that is strongest at the top of the box and fades to nothing at the bottom.
fn paint(in: Input, p: Params) -> vec4f {
    let gloss = p.strength * (1.0 - in.pos.y / in.size.y);
    return p.tint * gloss;
}
