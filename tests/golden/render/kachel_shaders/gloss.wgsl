// The same shader as `main.kl`'s `gloss`, written in WGSL: a gradient from left to right in the tint.
struct Params {
    strength: f32,
    tint: vec4f,
}

fn paint(in: Input, p: Params) -> vec4f {
    let k = in.pos.x / in.size.x;
    return p.tint * (p.strength * k);
}
