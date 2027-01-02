// An effect that adds a halo in its margin: where the picture is transparent, the tint shows where a sample
// 4 px away is opaque, eight samples around each point.
struct Params {
    strength: f32,
    tint: vec4f,
}

fn effect(in: Input, p: Params) -> vec4f {
    var near = 0.0;
    for (var k = 0; k < 8; k++) {
        let a = f32(k) * 0.7853982;
        near = max(near, content(in.pos + 4.0 * vec2f(cos(a), sin(a))).a);
    }
    let picture = content(in.pos);
    return picture + p.tint * (near * p.strength * (1.0 - picture.a));
}
