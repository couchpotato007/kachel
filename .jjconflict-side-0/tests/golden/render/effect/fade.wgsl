// An effect that fades its content by `amount`: the picture of the element and its children, times the amount.
struct Params {
    amount: f32,
}

fn effect(in: Input, p: Params) -> vec4f {
    return content(in.pos) * p.amount;
}
