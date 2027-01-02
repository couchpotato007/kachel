// The draw of one piece of an `Image` paint (M7-10, ADR 0079): a rectangle of the surface that shows a part of the
// picture, premultiplied, times its opacity, inside the box's rounded corners. The picture is sampled with its mip
// levels, and the sample never leaves the piece's own part of the picture, so a slice border does not bleed.

struct Piece {
    // The rectangle of the piece on the surface, in device pixels (x, y, w, h).
    dst: vec4<f32>,
    // The part of the picture it shows, in picture pixels (x, y, w, h).
    src: vec4<f32>,
    // The box the picture is clipped to, in device pixels (x, y, w, h).
    clip: vec4<f32>,
    // The corner radius of the box in device pixels (x), the opacity (y), the surface size in device pixels (z, w).
    style: vec4<f32>,
    // The size of the picture in pixels (x, y).
    size: vec4<f32>,
}

@group(0) @binding(0) var<uniform> piece: Piece;
@group(0) @binding(1) var picture: texture_2d<f32>;
@group(0) @binding(2) var picture_sampler: sampler;

@vertex
fn vs(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    // Two triangles over the piece: corners (0,0) (1,0) (0,1), then (0,1) (1,0) (1,1).
    let corner = vec2<f32>(
        f32(index == 1u || index == 4u || index == 5u),
        f32(index == 2u || index == 3u || index == 5u),
    );
    let p = piece.dst.xy + piece.dst.zw * corner;
    let surface = piece.style.zw;
    return vec4<f32>(p.x / surface.x * 2.0 - 1.0, 1.0 - p.y / surface.y * 2.0, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    // The coverage of the rounded box at this pixel's centre.
    let half = piece.clip.zw / 2.0;
    let centre = piece.clip.xy + half;
    let r = min(piece.style.x, min(half.x, half.y));
    let q = abs(pos.xy - centre) - (half - vec2<f32>(r));
    let distance = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
    let coverage = clamp(0.5 - distance, 0.0, 1.0);
    // The picture pixel under this device pixel, and how many picture pixels one device pixel covers.
    let source = piece.src.xy + (pos.xy - piece.dst.xy) / piece.dst.zw * piece.src.zw;
    let size = piece.size.xy;
    let dx = dpdx(source) / size;
    let dy = dpdy(source) / size;
    // The mip level the hardware picks is the one of these derivatives. Its half texel keeps the sample inside the
    // piece's own pixels: the piece's part of the picture is clamped to a range inset by that half texel.
    let lod = max(0.0, log2(max(length(dpdx(source)), length(dpdy(source)))));
    let inset = vec2<f32>(0.5 * exp2(lod));
    let middle = piece.src.xy + piece.src.zw / 2.0;
    let fits = inset * 2.0 <= piece.src.zw;
    let low = select(middle, piece.src.xy + inset, fits);
    let high = select(middle, piece.src.xy + piece.src.zw - inset, fits);
    let clamped = clamp(source, low, high) / size;
    let colour = textureSampleGrad(picture, picture_sampler, clamped, dx, dy);
    return colour * (piece.style.y * coverage);
}
