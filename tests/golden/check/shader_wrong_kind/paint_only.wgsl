struct Params {
    strength: f32,
    tint: vec4f,
}

fn paint(in: Input, p: Params) -> vec4f {
    let gloss = p.strength * (1.0 - in.pos.y / in.size.y);
    return p.tint * gloss;
}
