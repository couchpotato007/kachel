// A shader without parameters: a gradient from blue at the left edge to red at the right edge.
fn paint(in: Input) -> vec4f {
    let u = in.pos.x / in.size.x;
    return vec4f(u, 0.0, 1.0 - u, 1.0);
}
