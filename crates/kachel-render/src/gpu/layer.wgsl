// The layer pass (ADR 0078, M7-05): the texture of a layer is drawn at its offset, premultiplied, times its opacity.
// No sampler: the texel of each device pixel is loaded, so the layer moves by whole pixels.

struct Layer {
    // The offset in device pixels (x, y), the width and the height of the layer (z, w).
    geometry: vec4<f32>,
    // The opacity (x); the other components are unused.
    alpha: vec4<f32>,
}

@group(0) @binding(0) var<uniform> layer: Layer;
@group(0) @binding(1) var layer_texture: texture_2d<f32>;

@vertex
fn vs(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    // One triangle over the whole target; the fragments outside the layer are discarded.
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let local = pos.xy - layer.geometry.xy;
    if (local.x < 0.0 || local.y < 0.0 || local.x >= layer.geometry.z || local.y >= layer.geometry.w) {
        discard;
    }
    let texel = vec2<i32>(floor(local));
    return textureLoad(layer_texture, texel, 0) * layer.alpha.x;
}
