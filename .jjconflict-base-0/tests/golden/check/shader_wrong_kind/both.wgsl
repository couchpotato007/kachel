struct Params {
    strength: f32,
}

fn paint(in: Input, p: Params) -> vec4f {
    return vec4f(p.strength);
}

fn effect(in: Input, p: Params) -> vec4f {
    return vec4f(p.strength);
}
