struct Params {
    amount: f32,
}

fn effect(in: Input, p: Params) -> vec4f {
    return content(in.pos) * p.amount;
}
