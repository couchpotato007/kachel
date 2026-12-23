struct Params { n: i32, }

fn paint(in: Input, p: Params) -> vec4f {
    return vec4f(1.0, 0.0, 0.0, 1.0) * f32(p.n);
}
