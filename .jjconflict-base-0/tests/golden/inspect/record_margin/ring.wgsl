struct Params {
    amount: f32,
}

// Paints blue where the content is transparent: the margin around the popup's box is a blue frame (ADR 0079).
fn effect(in: Input, p: Params) -> vec4f {
    let c = content(in.pos);
    return c + vec4f(0.0, 0.0, 1.0, 1.0) * (1.0 - c.a) * p.amount;
}
