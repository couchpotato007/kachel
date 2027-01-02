// The twin of the Kachel effect `blur` in `main.kl`: a 3x3 blur of the picture, 4 logical pixels apart, that reads
// `content` at nine places. The sum is premultiplied, so the average of the nine samples is a premultiplied colour.
struct Params {
    amount: f32,
}

fn effect(in: Input, p: Params) -> vec4f {
    var sum = vec4f(0.0, 0.0, 0.0, 0.0);
    for (var dy = -1; dy < 2; dy++) {
        for (var dx = -1; dx < 2; dx++) {
            sum = sum + content(in.pos + vec2f(f32(dx), f32(dy)) * 4.0);
        }
    }
    return sum * (p.amount / 9.0);
}
