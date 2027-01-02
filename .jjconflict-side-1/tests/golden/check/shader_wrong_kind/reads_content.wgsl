struct Params {
    strength: f32,
}

fn paint(in: Input, p: Params) -> vec4f {
    return content(in.pos) * p.strength;
}
