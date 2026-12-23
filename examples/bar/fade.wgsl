// An effect that fades the picture of its element and children by `amount` (#174): the title of the calendar dissolves
// in and out with it. It reads no time: the motion of `starting` and `exiting` gives the amount.
struct Params {
    amount: f32,
}

fn effect(in: Input, p: Params) -> vec4f {
    return content(in.pos) * p.amount;
}
