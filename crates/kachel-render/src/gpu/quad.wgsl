// One instanced quad per rectangle or border (ADR 0060): the signed distance to a rounded rectangle gives 1 device pixel
// of antialiasing. A border is the outer rounded rectangle without the inner one. Output is premultiplied.
struct Globals {
    resolution: vec4<f32>, // xy = surface size in device pixels
};
@group(0) @binding(0) var<uniform> globals: Globals;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @interpolate(flat) @location(0) rect: vec4<f32>,   // x, y, w, h of the outer rectangle
    @interpolate(flat) @location(1) inner: vec4<f32>,  // x, y, w, h of the hole of a border
    @interpolate(flat) @location(2) params: vec4<f32>, // outer radius, hole radius, has hole (0 or 1), unused
    @interpolate(flat) @location(3) color: vec4<f32>,  // straight RGBA
};

@vertex
fn vs(
    @builtin(vertex_index) vi: u32,
    @location(0) rect: vec4<f32>,
    @location(1) inner: vec4<f32>,
    @location(2) params: vec4<f32>,
    @location(3) color: vec4<f32>,
) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let c = corners[vi];
    let px = rect.xy + c * rect.zw;
    let ndc = vec2<f32>(px.x / globals.resolution.x * 2.0 - 1.0, 1.0 - px.y / globals.resolution.y * 2.0);
    var out: VsOut;
    out.pos = vec4<f32>(ndc, 0.0, 1.0);
    out.rect = rect;
    out.inner = inner;
    out.params = params;
    out.color = color;
    return out;
}

// Signed distance to a rounded rectangle centred at c with half extents h and corner radius r.
fn sdf_round_rect(p: vec2<f32>, c: vec2<f32>, h: vec2<f32>, r: f32) -> f32 {
    let q = abs(p - c) - h + vec2<f32>(r, r);
    return length(max(q, vec2<f32>(0.0, 0.0))) + min(max(q.x, q.y), 0.0) - r;
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let p = in.pos.xy; // pixel centre, device pixels
    let outer_c = in.rect.xy + in.rect.zw * 0.5;
    let outer_h = in.rect.zw * 0.5;
    var coverage = clamp(0.5 - sdf_round_rect(p, outer_c, outer_h, in.params.x), 0.0, 1.0);
    if (in.params.z > 0.5) {
        let inner_c = in.inner.xy + in.inner.zw * 0.5;
        let inner_h = in.inner.zw * 0.5;
        let hole = clamp(0.5 - sdf_round_rect(p, inner_c, inner_h, in.params.y), 0.0, 1.0);
        coverage = coverage * (1.0 - hole);
    }
    let alpha = coverage * in.color.a;
    return vec4<f32>(in.color.rgb * alpha, alpha);
}
