//! The geometry of an `Image` paint and the mip levels of its picture (M7-10, ADR 0079). Both are plain functions, so
//! the rules of `fit` and `slice` are tested without a GPU; the GPU draws the pieces they give (`gpu::Gpu::render`).

use kachel_image::Fit;

/// One piece of an image: the rectangle `dst` it covers in logical pixels of the surface (`[x, y, w, h]`), and the part
/// `src` of the picture it shows, in picture pixels (`[x, y, w, h]`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ImagePiece {
    pub(crate) dst: [f32; 4],
    pub(crate) src: [f32; 4],
}

/// The pieces that draw a picture of `picture` (width, height in pixels) into the box `bx` (`[x, y, w, h]`, logical
/// pixels). Without `slice` the picture is one piece, placed by `fit`: `Stretch` covers the box, `Contain` is the
/// largest centred part with the picture's ratio, `Cover` the smallest part with that ratio that fills the box, where
/// the picture is cut to the box. With `slice` (> 0) the picture is nine pieces, and `fit` has no effect: the corners
/// keep `slice` logical pixels on the surface and `slice * unit` picture pixels in the source, the edges are stretched
/// along one axis and the middle along both. `unit` is the picture's pixels per logical pixel of the source (1 for a
/// PNG, the device scale for an SVG rastered at the device size). A slice over half of the box or of the picture is
/// reduced to that half, per axis. Pieces with an empty side are left out.
pub(crate) fn pieces(bx: [f32; 4], picture: (u32, u32), fit: Fit, slice: f32, unit: f32) -> Vec<ImagePiece> {
    let [x, y, w, h] = bx;
    let (pw, ph) = (picture.0 as f32, picture.1 as f32);
    if w <= 0.0 || h <= 0.0 || pw <= 0.0 || ph <= 0.0 {
        return Vec::new();
    }
    let slice = slice.max(0.0);
    if slice > 0.0 {
        // Screen corners and source corners, per axis: `slice` on the screen, `slice * unit` in the source, at most
        // half of the box or of the picture.
        let (cx, cy) = (slice.min(w / 2.0), slice.min(h / 2.0));
        let source = slice * unit.max(0.0);
        let (sx, sy) = (source.min(pw / 2.0), source.min(ph / 2.0));
        let xs = [x, x + cx, x + w - cx, x + w];
        let ys = [y, y + cy, y + h - cy, y + h];
        let us = [0.0, sx, pw - sx, pw];
        let vs = [0.0, sy, ph - sy, ph];
        let mut out = Vec::with_capacity(9);
        for row in 0..3 {
            for col in 0..3 {
                let dst = [xs[col], ys[row], xs[col + 1] - xs[col], ys[row + 1] - ys[row]];
                let src = [us[col], vs[row], us[col + 1] - us[col], vs[row + 1] - vs[row]];
                if dst[2] > 0.0 && dst[3] > 0.0 && src[2] > 0.0 && src[3] > 0.0 {
                    out.push(ImagePiece { dst, src });
                }
            }
        }
        return out;
    }
    let full = [0.0, 0.0, pw, ph];
    let piece = match fit {
        Fit::Stretch => ImagePiece { dst: bx, src: full },
        Fit::Contain => {
            let k = (w / pw).min(h / ph);
            let (dw, dh) = (pw * k, ph * k);
            ImagePiece { dst: [x + (w - dw) / 2.0, y + (h - dh) / 2.0, dw, dh], src: full }
        }
        Fit::Cover => {
            let k = (w / pw).max(h / ph);
            let (sw, sh) = (w / k, h / k);
            ImagePiece { dst: bx, src: [(pw - sw) / 2.0, (ph - sh) / 2.0, sw, sh] }
        }
    };
    vec![piece]
}

/// The mip levels of a picture of `width` x `height` pixels, premultiplied RGBA8 (`pixels`): the picture itself, then
/// each level halves both sides, rounding down and to at least 1 pixel, and averages the 2 x 2 pixels above it,
/// premultiplied and rounded to the nearest value, until the level is 1 x 1. An odd last row or column is left out of
/// the next level, as the GPU's own mip chains leave it out. Each level is `(width, height, pixels)`.
pub(crate) fn mip_levels(width: u32, height: u32, pixels: &[u8]) -> Vec<(u32, u32, Vec<u8>)> {
    let mut levels = vec![(width, height, pixels.to_vec())];
    loop {
        let (w, h, src) = levels.last().expect("the first level");
        if *w == 1 && *h == 1 {
            return levels;
        }
        let (w, h) = (*w, *h);
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let mut out = Vec::with_capacity((nw * nh * 4) as usize);
        for y in 0..nh {
            for x in 0..nw {
                let xs = [2 * x, (2 * x + 1).min(w - 1)];
                let ys = [2 * y, (2 * y + 1).min(h - 1)];
                for channel in 0..4 {
                    let mut sum = 0u32;
                    for sy in ys {
                        for sx in xs {
                            sum += u32::from(src[((sy * w + sx) * 4 + channel) as usize]);
                        }
                    }
                    out.push(((sum + 2) / 4) as u8);
                }
            }
        }
        levels.push((nw, nh, out));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOX: [f32; 4] = [10.0, 20.0, 40.0, 30.0];

    /// `pieces` of a PNG, whose picture pixels are its logical units (`unit` 1).
    fn pieces_px(bx: [f32; 4], picture: (u32, u32), fit: Fit, slice: f32) -> Vec<ImagePiece> {
        pieces(bx, picture, fit, slice, 1.0)
    }

    /// Stretch covers the whole box with the whole picture.
    #[test]
    fn stretch_is_the_whole_picture_in_the_whole_box() {
        assert_eq!(pieces_px(BOX, (4, 2), Fit::Stretch, 0.0), [ImagePiece { dst: BOX, src: [0.0, 0.0, 4.0, 2.0] }]);
    }

    /// Contain is the largest centred part with the picture's ratio: a 4 x 2 picture in a 40 x 30 box is 40 x 20,
    /// centred vertically.
    #[test]
    fn contain_is_the_largest_centred_part_with_the_ratio() {
        assert_eq!(
            pieces_px(BOX, (4, 2), Fit::Contain, 0.0),
            [ImagePiece { dst: [10.0, 25.0, 40.0, 20.0], src: [0.0, 0.0, 4.0, 2.0] }]
        );
    }

    /// Cover is the smallest part with the ratio that fills the box: the box is 4 to 3 and the 4 x 2 picture is scaled
    /// to the box's height (15 times), so 40 / 15 = 8/3 of its width is shown, centred, and the whole box is covered.
    #[test]
    fn cover_cuts_the_picture_to_the_box() {
        let shown = 8.0 / 3.0;
        let got = pieces_px(BOX, (4, 2), Fit::Cover, 0.0);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].dst, BOX);
        let src = got[0].src;
        let expected = [(4.0 - shown) / 2.0, 0.0, shown, 2.0];
        assert!(src.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-4), "{src:?} is {expected:?}");
    }

    /// Nine slices: the corners keep their size on the surface and in the source, the edges stretch along one axis and
    /// the middle along both.
    #[test]
    fn nine_slices_keep_the_corners_and_stretch_the_rest() {
        let got = pieces_px([0.0, 0.0, 20.0, 10.0], (10, 8), Fit::Stretch, 2.0);
        assert_eq!(got.len(), 9);
        let corner_tl = ImagePiece { dst: [0.0, 0.0, 2.0, 2.0], src: [0.0, 0.0, 2.0, 2.0] };
        let corner_br = ImagePiece { dst: [18.0, 8.0, 2.0, 2.0], src: [8.0, 6.0, 2.0, 2.0] };
        let top = ImagePiece { dst: [2.0, 0.0, 16.0, 2.0], src: [2.0, 0.0, 6.0, 2.0] };
        let middle = ImagePiece { dst: [2.0, 2.0, 16.0, 6.0], src: [2.0, 2.0, 6.0, 4.0] };
        for piece in [corner_tl, corner_br, top, middle] {
            assert!(got.contains(&piece), "{piece:?} is one of {got:?}");
        }
    }

    /// `fit` has no effect with a slice: the same nine pieces for every fit.
    #[test]
    fn fit_has_no_effect_with_a_slice() {
        let stretch = pieces_px(BOX, (10, 8), Fit::Stretch, 3.0);
        assert_eq!(pieces_px(BOX, (10, 8), Fit::Contain, 3.0), stretch);
        assert_eq!(pieces_px(BOX, (10, 8), Fit::Cover, 3.0), stretch);
    }

    /// A slice over half of the box is reduced to that half, and one over half of the picture to its half, per axis.
    #[test]
    fn a_slice_over_half_of_the_box_or_the_picture_is_reduced_to_that_half() {
        let got = pieces_px([0.0, 0.0, 8.0, 40.0], (6, 40), Fit::Stretch, 5.0);
        let corner = got.iter().find(|p| p.dst[0] == 0.0 && p.dst[1] == 0.0).expect("the top left corner");
        assert_eq!(corner.dst, [0.0, 0.0, 4.0, 5.0], "the width is half of the box, the height is the slice");
        assert_eq!(corner.src, [0.0, 0.0, 3.0, 5.0], "the width is half of the picture, the height is the slice");
    }

    /// Empty boxes and empty pictures draw nothing.
    #[test]
    fn an_empty_box_or_picture_has_no_pieces() {
        assert!(pieces_px([0.0, 0.0, 0.0, 5.0], (4, 4), Fit::Stretch, 0.0).is_empty());
        assert!(pieces_px(BOX, (0, 4), Fit::Cover, 2.0).is_empty());
    }

    /// The mip levels halve both sides down to 1 x 1, and each pixel is the premultiplied average of the 2 x 2 above
    /// it: a black and white checker of 2 x 2 becomes one grey pixel.
    #[test]
    fn mip_levels_average_their_pixels_down_to_one_pixel() {
        let white = [255, 255, 255, 255];
        let black = [0, 0, 0, 255];
        let pixels: Vec<u8> = [white, black, black, white].concat();
        let levels = mip_levels(2, 2, &pixels);
        let sizes: Vec<(u32, u32)> = levels.iter().map(|(w, h, _)| (*w, *h)).collect();
        assert_eq!(sizes, [(2, 2), (1, 1)]);
        assert_eq!(levels[1].2, [128, 128, 128, 255], "the average of two whites and two blacks, rounded");
    }

    /// A picture of 3 x 1 has one level below it, 1 x 1: the side rounds down, and a side of 1 stays 1.
    #[test]
    fn mip_levels_of_an_odd_side_round_down_to_one_pixel() {
        let pixels = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let levels = mip_levels(3, 1, &pixels);
        let sizes: Vec<(u32, u32)> = levels.iter().map(|(w, h, _)| (*w, *h)).collect();
        assert_eq!(sizes, [(3, 1), (1, 1)]);
    }

    /// The source of a slice is `slice * unit` picture pixels, and the screen corners stay `slice` logical pixels: a
    /// picture rastered at the device scale 2 (`unit` 2) has corners of 2 logical pixels that are 4 pixels of the
    /// raster.
    #[test]
    fn the_source_slice_is_the_slice_times_the_unit() {
        let got = pieces([0.0, 0.0, 20.0, 10.0], (20, 16), Fit::Stretch, 2.0, 2.0);
        let corner_tl = ImagePiece { dst: [0.0, 0.0, 2.0, 2.0], src: [0.0, 0.0, 4.0, 4.0] };
        assert!(got.contains(&corner_tl), "{corner_tl:?} is one of {got:?}");
    }
}
