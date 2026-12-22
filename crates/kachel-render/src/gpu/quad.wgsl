// One instanced quad per rectangle, border, shadow or gradient (ADR 0060, ADR 0070): the signed distance to a rounded
// rectangle gives 1 device pixel of antialiasing. A border is the outer rounded rectangle without the inner one. A
// shadow is a blurred rounded rectangle (an error function of the distance) outside its element. A gradient mixes its
// stops in premultiplied OKLab. Output is premultiplied. The kind is `params.w`: 0 rectangle or border, 1 shadow, 2 gradient.
struct Globals {
    resolution: vec4<f32>, // xy = surface size in device pixels
};
@group(0) @binding(0) var<uniform> globals: Globals;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @interpolate(flat) @location(0) rect: vec4<f32>,   // x, y, w, h of the outer rectangle
    @interpolate(flat) @location(1) inner: vec4<f32>,  // x, y, w, h of the hole of a border, or of the shadow
    @interpolate(flat) @location(2) params: vec4<f32>, // see the kinds above
    @interpolate(flat) @location(3) color: vec4<f32>,  // straight RGBA
    @interpolate(flat) @location(4) extra0: vec4<f32>, // shadow: element rectangle; gradient: direction, length, middle
    @interpolate(flat) @location(5) extra1: vec4<f32>, // gradient: the first stop, premultiplied OKLab
    @interpolate(flat) @location(6) extra2: vec4<f32>, // gradient: the middle stop
    @interpolate(flat) @location(7) extra3: vec4<f32>, // gradient: the last stop
};

@vertex
fn vs(
    @builtin(vertex_index) vi: u32,
    @location(0) rect: vec4<f32>,
    @location(1) inner: vec4<f32>,
    @location(2) params: vec4<f32>,
    @location(3) color: vec4<f32>,
    @location(4) extra0: vec4<f32>,
    @location(5) extra1: vec4<f32>,
    @location(6) extra2: vec4<f32>,
    @location(7) extra3: vec4<f32>,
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
    out.extra0 = extra0;
    out.extra1 = extra1;
    out.extra2 = extra2;
    out.extra3 = extra3;
    return out;
}

// Signed distance to a rounded rectangle centred at c with half extents h and corner radius r.
fn sdf_round_rect(p: vec2<f32>, c: vec2<f32>, h: vec2<f32>, r: f32) -> f32 {
    let q = abs(p - c) - h + vec2<f32>(r, r);
    return length(max(q, vec2<f32>(0.0, 0.0))) + min(max(q.x, q.y), 0.0) - r;
}

// The error function (Abramowitz and Stegun 7.1.26, the error below 1.5e-7).
fn erf(x: f32) -> f32 {
    let sign = select(-1.0, 1.0, x >= 0.0);
    let ax = abs(x);
    let t = 1.0 / (1.0 + 0.3275911 * ax);
    let poly = (((((1.061405429 * t - 1.453152027) * t + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t);
    return sign * (1.0 - poly * exp(-ax * ax));
}

// A shadow (ADR 0070): the coverage of the blurred shadow rectangle, that is 0.5 - 0.5 erf(d / (sigma sqrt 2)) for the
// signed distance d, and no paint under the element. A blur of 0 is the hard edge of a rectangle.
fn shadow_fs(in: VsOut, p: vec2<f32>) -> vec4<f32> {
    let shadow_c = in.inner.xy + in.inner.zw * 0.5;
    let shadow_h = in.inner.zw * 0.5;
    let d = sdf_round_rect(p, shadow_c, shadow_h, in.params.x);
    let sigma = in.params.y;
    var cov = clamp(0.5 - d, 0.0, 1.0);
    if (sigma > 0.0) {
        cov = clamp(0.5 - 0.5 * erf(d / (sigma * 1.41421356)), 0.0, 1.0);
    }
    let element_c = in.extra0.xy + in.extra0.zw * 0.5;
    let element_h = in.extra0.zw * 0.5;
    let under = clamp(0.5 - sdf_round_rect(p, element_c, element_h, in.params.z), 0.0, 1.0);
    let alpha = in.color.a * cov * (1.0 - under);
    return vec4<f32>(in.color.rgb * alpha, alpha);
}

// The sRGB transfer function, linear to encoded, per channel.
fn srgb_encode(c: vec3<f32>) -> vec3<f32> {
    let low = c * 12.92;
    let high = 1.055 * pow(max(c, vec3<f32>(0.0031308)), vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(high, low, c <= vec3<f32>(0.0031308));
}

// OKLab (Lab components, Björn Ottosson) to encoded sRGB, not clamped.
fn oklab_to_srgb(lab: vec3<f32>) -> vec3<f32> {
    let l_ = lab.x + 0.3963377774 * lab.y + 0.2158037573 * lab.z;
    let m_ = lab.x - 0.1055613458 * lab.y - 0.0638541728 * lab.z;
    let s_ = lab.x - 0.0894841775 * lab.y - 1.2914855480 * lab.z;
    let l = l_ * l_ * l_;
    let m = m_ * m_ * m_;
    let s = s_ * s_ * s_;
    let linear = vec3<f32>(
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
    );
    return srgb_encode(clamp(linear, vec3<f32>(0.0), vec3<f32>(1.0)));
}

// A gradient (ADR 0070): the position t along the gradient line, the stops mixed in premultiplied OKLab, the colour
// inside the rounded rectangle as its coverage.
fn gradient_fs(in: VsOut, p: vec2<f32>) -> vec4<f32> {
    let c = in.rect.xy + in.rect.zw * 0.5;
    let h = in.rect.zw * 0.5;
    let cov = clamp(0.5 - sdf_round_rect(p, c, h, in.params.x), 0.0, 1.0);
    let dir = in.extra0.xy;
    let len = in.extra0.z;
    var t = 0.5;
    if (len > 0.0) {
        t = clamp(dot(p - c, dir) / len + 0.5, 0.0, 1.0);
    }
    if (in.extra2.z > 0.5) {
        // A segment of a gradient with more than three stops (M6-04): its two stops over [t0, t1], nothing outside it.
        // The last segment includes t = 1, since t is clamped to [0, 1].
        let t0 = in.extra2.x;
        let t1 = in.extra2.y;
        let last = t1 >= 1.0;
        if (t < t0 || (t >= t1 && !last) || t > t1) {
            return vec4<f32>(0.0);
        }
        let seg = mix(in.extra1, in.extra3, (t - t0) / max(t1 - t0, 1e-6));
        if (seg.w <= 0.0) {
            return vec4<f32>(0.0);
        }
        let seg_rgb = oklab_to_srgb(seg.xyz / seg.w);
        let seg_alpha = seg.w * cov;
        return vec4<f32>(clamp(seg_rgb, vec3<f32>(0.0), vec3<f32>(1.0)) * seg_alpha, seg_alpha);
    }
    var m: vec4<f32>;
    if (in.extra0.w > 0.5) {
        if (t < 0.5) {
            m = mix(in.extra1, in.extra2, t * 2.0);
        } else {
            m = mix(in.extra2, in.extra3, (t - 0.5) * 2.0);
        }
    } else {
        m = mix(in.extra1, in.extra3, t);
    }
    if (m.w <= 0.0) {
        return vec4<f32>(0.0);
    }
    let rgb = oklab_to_srgb(m.xyz / m.w);
    let alpha = m.w * cov;
    return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)) * alpha, alpha);
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let p = in.pos.xy; // pixel centre, device pixels
    if (in.params.w > 1.5) {
        return gradient_fs(in, p);
    }
    if (in.params.w > 0.5) {
        return shadow_fs(in, p);
    }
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
