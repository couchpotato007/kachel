struct Params {
    strength: f32,
    tint: vec4f,
}

fn paint(in: Input, p: Params) -> vec4f {
    let gloss = p.strength +;
    return p.tint * gloss;
}
