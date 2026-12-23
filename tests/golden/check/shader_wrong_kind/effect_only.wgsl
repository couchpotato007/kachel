struct Params {
    strength: f32,
}

fn effect(in: Input, p: Params) -> vec4f {
    return vec4f(p.strength);
}
