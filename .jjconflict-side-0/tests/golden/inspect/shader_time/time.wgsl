// The red channel follows the time, so the shader reads `in.time` and keeps its surface drawing (ADR 0079).
fn paint(in: Input) -> vec4f {
    return vec4f(0.5 + 0.5 * sin(in.time), 0.0, 0.0, 1.0);
}
