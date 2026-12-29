//! Pictures made of raw pixels (M13, ADR 0106): `icons.pixels` turns the pixels that a service sent into the value of a
//! picture. The value is an own encoding in a `Bytes`, not a picture file, so the form is read by `decode` alone.
//! Pixels that do not match their size are a broken picture, which is a value too: `decode` gives its reason.

use crate::{hash_of, premultiply, Picture};
use std::sync::Arc;

/// The first bytes of every value that `pixels` makes.
pub const MAGIC: &[u8; 4] = b"KPIX";
/// The version of the form after the magic.
pub const VERSION: u8 = 1;
/// The largest side of the pixels a service may send, in pixels.
pub const MAX_SIDE: i64 = 4096;

const PICTURE: u8 = 0;
const BROKEN: u8 = 1;
/// The bytes before the number of a value: the magic, the version and the tag.
const PREFIX: usize = 6;
/// The bytes before the body: the prefix and the number of the value, a `u64` little endian, which is the hash of the
/// tag and the body (`number`). `content_key` takes it as the key of the value, so no pixels are hashed for a key.
const HEADER: usize = PREFIX + 8;
/// The bytes of a picture's size: the original and the kept width and height, as `u32`.
const SIZES: usize = 16;

/// The layout of one pixel of the data a service sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// Red, green, blue: 3 bytes, opaque.
    Rgb,
    /// Red, green, blue, alpha: 4 bytes, alpha last.
    Rgba,
    /// Alpha, red, green, blue: 4 bytes, alpha first (the tray's ARGB32 in network order).
    Argb,
}

impl Layout {
    /// The layout of a tag from `kachel/icons` (0 `Rgb`, 1 `Rgba`, 2 `Argb`); `None` for any other tag.
    pub fn from_tag(tag: i64) -> Option<Layout> {
        match tag {
            0 => Some(Layout::Rgb),
            1 => Some(Layout::Rgba),
            2 => Some(Layout::Argb),
            _ => None,
        }
    }

    /// The bytes of one pixel.
    fn bytes(self) -> usize {
        match self {
            Layout::Rgb => 3,
            Layout::Rgba | Layout::Argb => 4,
        }
    }
}

/// The value of `icons.pixels`: the pixels of `data` as premultiplied RGBA8, or the reason they are broken.
///
/// `width` and `height` are the size in pixels, `stride` the bytes from one row to the next (the last row may lack its
/// padding). A picture whose longest side is over `side` is scaled down once, with a box filter, to exactly `side` on
/// its longest side and its proportions kept; `side` under 1 counts as 1. Nothing here panics, whatever the numbers.
pub fn pixels(data: &[u8], width: i64, height: i64, stride: i64, layout: Layout, side: i64) -> Vec<u8> {
    match picture(data, width, height, stride, layout, side) {
        Ok(picture) => encode(&picture),
        Err(reason) => broken(&reason),
    }
}

/// The longest reason of a broken picture, in bytes; a longer one is cut at a character before this limit, so a value
/// stays small whatever the program writes as its reason.
pub const REASON_LIMIT: usize = 200;

/// The value of a broken picture with `reason`, as `pixels` makes it for a call it cannot answer (a layout tag that is
/// not one), and as `icons.broken` makes it for a program's own reason. The reason is cut to `REASON_LIMIT` bytes.
pub fn broken(reason: &str) -> Vec<u8> {
    let mut end = reason.len().min(REASON_LIMIT);
    while !reason.is_char_boundary(end) {
        end -= 1;
    }
    let reason = &reason[..end];
    let mut body = (reason.len() as u32).to_le_bytes().to_vec();
    body.extend_from_slice(reason.as_bytes());
    seal(BROKEN, &body)
}

/// The number that a value of `icons.pixels` stores after its tag, if `bytes` has the magic, the version and that
/// number; `None` for any other bytes. `content_key` is this number, so a held key gives its held picture whatever
/// the bytes are: a forged value with a held number is not checked again, and one with a number not held is refused by
/// `decode`.
pub fn stored_key(bytes: &[u8]) -> Option<u64> {
    if bytes.len() < HEADER || &bytes[..4] != MAGIC || bytes[4] != VERSION {
        return None;
    }
    Some(u64::from_le_bytes([bytes[6], bytes[7], bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13]]))
}

/// The picture of a value that `pixels` made, its original size and its pixels; or the reason that it is broken. A
/// value that `pixels` did not make is an error that says so, and so is one whose number does not match its tag and
/// body.
pub fn decode(bytes: &[u8]) -> Result<Picture, String> {
    let foreign = || "the bytes were not made by `icons.pixels`".to_string();
    if bytes.len() < HEADER || &bytes[..4] != MAGIC || bytes[4] != VERSION {
        return Err(foreign());
    }
    let body = &bytes[HEADER..];
    if stored_key(bytes) != Some(number(bytes[5], body)) {
        return Err(foreign());
    }
    match bytes[5] {
        PICTURE => {
            if body.len() < SIZES {
                return Err(foreign());
            }
            let word = |i: usize| u32::from_le_bytes([body[i], body[i + 1], body[i + 2], body[i + 3]]);
            let (width, height) = (word(0), word(4));
            let (kept_w, kept_h) = (word(8), word(12));
            let pixels = &body[SIZES..];
            let expected = (kept_w as usize).checked_mul(kept_h as usize).and_then(|n| n.checked_mul(4));
            if expected != Some(pixels.len()) || kept_w == 0 || kept_h == 0 {
                return Err(foreign());
            }
            let pixels = pixels.to_vec();
            let hash = hash_of(&(kept_w, kept_h, &pixels));
            Ok(Picture { width: kept_w, height: kept_h, full: (width, height), pixels, hash, mips: Vec::new() })
        }
        BROKEN => {
            if body.len() < 4 {
                return Err(foreign());
            }
            let len = u32::from_le_bytes([body[0], body[1], body[2], body[3]]) as usize;
            match body[4..].get(..len) {
                Some(text) if text.len() == body.len() - 4 => Err(String::from_utf8_lossy(text).into_owned()),
                _ => Err(foreign()),
            }
        }
        _ => Err(foreign()),
    }
}

/// The value with `tag` and `body`: the magic, the version, the tag, the number of the value and the body.
fn seal(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    out.push(VERSION);
    out.push(tag);
    out.extend_from_slice(&number(tag, body).to_le_bytes());
    out.extend_from_slice(body);
    out
}

/// The number of a value with `tag` and `body`: the hash of the tag and the body, the key that `stored_key` reads.
fn number(tag: u8, body: &[u8]) -> u64 {
    hash_of(&(tag, body))
}

fn encode(picture: &Picture) -> Vec<u8> {
    let mut body = Vec::with_capacity(SIZES + picture.pixels.len());
    for n in [picture.full.0, picture.full.1, picture.width, picture.height] {
        body.extend_from_slice(&n.to_le_bytes());
    }
    body.extend_from_slice(&picture.pixels);
    seal(PICTURE, &body)
}

/// The picture that the data makes, or the reason it is broken.
fn picture(data: &[u8], width: i64, height: i64, stride: i64, layout: Layout, side: i64) -> Result<Picture, String> {
    if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
        return Err(format!("the size {width} x {height} is not between 1 and {MAX_SIDE} pixels a side"));
    }
    let channels = layout.bytes() as i128;
    let row = i128::from(width) * channels;
    if i128::from(stride) < row {
        return Err(format!("the stride {stride} is less than a row of {row} bytes"));
    }
    let needed = (i128::from(height) - 1) * i128::from(stride) + row;
    if (data.len() as i128) < needed {
        return Err(format!("the data has {} bytes, {needed} are needed", data.len()));
    }
    let (w, h) = (i128::from(width), i128::from(height));
    let (kept_w, kept_h) = kept_size(w, h, i128::from(side.max(1)));
    let source = premultiplied(data, width as usize, height as usize, stride as usize, layout);
    let pixels = scaled(source, width as usize, height as usize, kept_w as usize, kept_h as usize);
    let (kept_w, kept_h) = (kept_w as u32, kept_h as u32);
    let hash = hash_of(&(kept_w, kept_h, &pixels));
    Ok(Picture { width: kept_w, height: kept_h, full: (width as u32, height as u32), pixels, hash, mips: Vec::new() })
}

/// The kept size of a picture of `w` x `h` pixels: a picture whose longest side is over `side` is kept with that side
/// as its longest one and its proportions kept (at least 1 pixel); a smaller one is kept as it is.
fn kept_size(w: i128, h: i128, side: i128) -> (i128, i128) {
    if w.max(h) <= side {
        (w, h)
    } else if w >= h {
        (side, ((h * side + w / 2) / w).max(1))
    } else {
        (((w * side + h / 2) / h).max(1), side)
    }
}

/// The premultiplied RGBA8 pixels of a `width` x `height` picture, as they are when kept at the size `kept_w` x `kept_h`:
/// unchanged when the size is the same, else averaged down once.
fn scaled(source: Vec<u8>, width: usize, height: usize, kept_w: usize, kept_h: usize) -> Vec<u8> {
    if (kept_w, kept_h) == (width, height) {
        source
    } else {
        box_filter(&source, width, height, kept_w, kept_h)
    }
}

/// The pixels as premultiplied RGBA8, row by row from the top left, without the padding of the rows.
fn premultiplied(data: &[u8], width: usize, height: usize, stride: usize, layout: Layout) -> Vec<u8> {
    let mut out = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        let row = &data[y * stride..];
        for x in 0..width {
            let p = &row[x * layout.bytes()..][..layout.bytes()];
            let [r, g, b, a] = match layout {
                Layout::Rgb => [p[0], p[1], p[2], 255],
                Layout::Rgba => [p[0], p[1], p[2], p[3]],
                Layout::Argb => [p[1], p[2], p[3], p[0]],
            };
            out.extend_from_slice(&premultiply(r, g, b, a));
        }
    }
    out
}

/// The area average of premultiplied RGBA8 pixels: each pixel of the `kept_w` x `kept_h` result is the mean of the
/// source pixels it covers, rounded to the nearest value. Every pixel covers at least one source pixel.
fn box_filter(source: &[u8], width: usize, height: usize, kept_w: usize, kept_h: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(kept_w * kept_h * 4);
    for y in 0..kept_h {
        let (y0, y1) = span(y, height, kept_h);
        for x in 0..kept_w {
            let (x0, x1) = span(x, width, kept_w);
            let mut sum = [0u64; 4];
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let at = (sy * width + sx) * 4;
                    for (c, total) in sum.iter_mut().enumerate() {
                        *total += u64::from(source[at + c]);
                    }
                }
            }
            let count = ((x1 - x0) * (y1 - y0)) as u64;
            out.extend(sum.iter().map(|total| ((total + count / 2) / count) as u8));
        }
    }
    out
}

/// The source rows or columns `[start, end)` that result pixel `i` of `kept` covers, of `size` in all; never empty.
fn span(i: usize, size: usize, kept: usize) -> (usize, usize) {
    let start = i * size / kept;
    let end = ((i + 1) * size / kept).max(start + 1);
    (start, end)
}

/// The largest PNG file that `png` reads, in bytes.
const PNG_LIMIT: usize = 4 * 1024 * 1024;

/// The value of a picture made of the PNG file `data`, as a service sends its icons (ADR 0106, #272). The pixels are those
/// of `decode_png`, already premultiplied, and a picture whose longest side is over `side` is scaled down once, as `pixels`
/// scales it (`side` under 1 counts as 1). A file over 4 MiB, a header with a size over `MAX_SIDE` (checked before any
/// pixel is read) and any file that `decode_png` refuses are broken pictures, with their reason. Nothing here panics.
pub fn png(data: &[u8], side: i64) -> Vec<u8> {
    match png_picture(data, side) {
        Ok(picture) => encode(&picture),
        Err(reason) => broken(&reason),
    }
}

/// The picture of a PNG file, scaled to `side`, or the reason it is broken.
fn png_picture(data: &[u8], side: i64) -> Result<Picture, String> {
    if data.len() > PNG_LIMIT {
        return Err(format!("the PNG has {} bytes, over 4 MiB", data.len()));
    }
    if let Some((width, height)) = png_header_size(data) {
        if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
            return Err(format!("the size {width} x {height} is not between 1 and {MAX_SIDE} pixels a side"));
        }
    }
    let decoded = crate::decode_png(data)?;
    let (w, h) = (i128::from(decoded.width), i128::from(decoded.height));
    let (kept_w, kept_h) = kept_size(w, h, i128::from(side.max(1)));
    let pixels =
        scaled(decoded.pixels, decoded.width as usize, decoded.height as usize, kept_w as usize, kept_h as usize);
    let (kept_w, kept_h) = (kept_w as u32, kept_h as u32);
    let hash = hash_of(&(kept_w, kept_h, &pixels));
    Ok(Picture { width: kept_w, height: kept_h, full: decoded.full, pixels, hash, mips: Vec::new() })
}

/// The width and the height that the header of a PNG file says, when its first chunk is the header (`IHDR`); `None`
/// for any other bytes, which `decode_png` then judges.
pub(crate) fn png_header_size(data: &[u8]) -> Option<(i64, i64)> {
    let head = data.get(..24)?;
    if &head[..8] != b"\x89PNG\r\n\x1a\n" || &head[12..16] != b"IHDR" {
        return None;
    }
    let word = |i: usize| i64::from(u32::from_be_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]));
    Some((word(16), word(20)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pixels of a picture as the test reads them: `(full, kept, pixels)`.
    fn read(bytes: &[u8]) -> ((u32, u32), (u32, u32), Vec<u8>) {
        let picture = decode(bytes).unwrap_or_else(|reason| panic!("not a picture: {reason}"));
        (picture.full, (picture.width, picture.height), picture.pixels)
    }

    #[test]
    fn rgb_reads_three_bytes_a_pixel_and_skips_the_padding_of_each_row() {
        // Two rows of two pixels; the stride is 8, so each row ends with two padding bytes (0xee) that are not pixels.
        let data = [1, 2, 3, 4, 5, 6, 0xee, 0xee, 7, 8, 9, 10, 11, 12];
        let (full, kept, out) = read(&pixels(&data, 2, 2, 8, Layout::Rgb, 16));
        assert_eq!((full, kept), ((2, 2), (2, 2)));
        assert_eq!(out, [1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255]);
    }

    #[test]
    fn rgba_has_alpha_last_and_is_premultiplied() {
        // 200 * 128 / 255 rounds to 100, 100 * 128 / 255 to 50, and the alpha stays 128.
        let (_, _, out) = read(&pixels(&[200, 100, 0, 128], 1, 1, 4, Layout::Rgba, 16));
        assert_eq!(out, [100, 50, 0, 128]);
    }

    #[test]
    fn argb_has_alpha_first() {
        let (_, _, out) = read(&pixels(&[255, 10, 20, 30], 1, 1, 4, Layout::Argb, 16));
        assert_eq!(out, [10, 20, 30, 255]);
    }

    #[test]
    fn the_last_row_may_lack_its_padding() {
        // Stride 8 and width 2 of 3 bytes: the data of the last row ends at 8 + 6 = 14 bytes.
        let data = [1, 2, 3, 4, 5, 6, 0, 0, 7, 8, 9, 10, 11, 12];
        assert_eq!(read(&pixels(&data, 2, 2, 8, Layout::Rgb, 2)).1, (2, 2));
        let short = pixels(&data[..13], 2, 2, 8, Layout::Rgb, 2);
        assert!(decode(&short).unwrap_err().contains("13 bytes, 14 are needed"));
    }

    #[test]
    fn longer_data_than_needed_is_fine() {
        let data = [9u8; 40];
        assert_eq!(read(&pixels(&data, 1, 1, 4, Layout::Rgba, 1)).1, (1, 1));
    }

    #[test]
    fn a_larger_picture_is_scaled_to_the_side_with_its_proportions_kept() {
        // 3000 x 1000 to a side of 100: 100 x 33 (1000 * 100 / 3000 = 33.3).
        let data = vec![0u8; 3000 * 1000 * 3];
        let (full, kept, out) = read(&pixels(&data, 3000, 1000, 9000, Layout::Rgb, 100));
        assert_eq!((full, kept), ((3000, 1000), (100, 33)));
        assert_eq!(out.len(), 100 * 33 * 4);
    }

    #[test]
    fn a_tall_picture_is_scaled_on_its_height() {
        let data = vec![0u8; 1 * 4096 * 4];
        let (full, kept, _) = read(&pixels(&data, 1, 4096, 4, Layout::Rgba, 10));
        assert_eq!((full, kept), ((1, 4096), (1, 10)));
    }

    #[test]
    fn a_picture_at_the_limit_is_kept_whole() {
        let data = vec![0u8; 4096 * 4];
        let (_, kept, _) = read(&pixels(&data, 4096, 1, 16384, Layout::Rgba, 4096));
        assert_eq!(kept, (4096, 1));
    }

    #[test]
    fn a_side_under_one_counts_as_one() {
        let data = [1u8, 2, 3, 4, 5, 6, 7, 8];
        assert_eq!(read(&pixels(&data, 2, 1, 6, Layout::Rgb, 0)).1, (1, 1));
        assert_eq!(read(&pixels(&data, 2, 1, 6, Layout::Rgb, -7)).1, (1, 1));
    }

    #[test]
    fn a_scaled_edge_mixes_transparent_and_opaque_pixels_premultiplied() {
        // A transparent white and an opaque white average to 128 in each channel, alpha included: 255 / 2 rounds up.
        let (_, kept, out) = read(&pixels(&[255, 255, 255, 0, 255, 255, 255, 255], 2, 1, 8, Layout::Rgba, 1));
        assert_eq!(kept, (1, 1));
        assert_eq!(out, [128, 128, 128, 128]);
    }

    #[test]
    fn a_scaled_picture_averages_the_pixels_it_covers() {
        // A 4 x 2 picture of gray levels 0, 40, 80, 120 in the first row and 160, 200, 240, 255 in the second, to 2 x
        // 1: each result pixel averages a 2 x 2 block: (0 + 40 + 160 + 200 + 2) / 4 = 100 and (80 + 120 + 240 + 255 +
        // 2) / 4 = 174.
        let data = [
            0, 0, 0, 40, 40, 40, 80, 80, 80, 120, 120, 120, 160, 160, 160, 200, 200, 200, 240, 240, 240, 255, 255, 255,
        ];
        let (_, kept, out) = read(&pixels(&data, 4, 2, 12, Layout::Rgb, 2));
        assert_eq!(kept, (2, 1));
        assert_eq!(out, [100, 100, 100, 255, 174, 174, 174, 255]);
    }

    #[test]
    fn the_form_is_the_header_the_sizes_and_the_pixels() {
        let bytes = pixels(&[1, 2, 3, 4, 5, 6], 2, 1, 6, Layout::Rgb, 16);
        assert_eq!(&bytes[..6], b"KPIX\x01\x00");
        assert_eq!(bytes.len(), 14 + 16 + 2 * 4);
        assert_eq!(&bytes[14..18], &2u32.to_le_bytes());
        assert_eq!(&bytes[18..22], &1u32.to_le_bytes());
    }

    #[test]
    fn the_key_of_a_value_is_the_number_it_stores() {
        let value = pixels(&[1, 2, 3, 4, 5, 6], 2, 1, 6, Layout::Rgb, 16);
        let number = u64::from_le_bytes(value[6..14].try_into().expect("eight bytes"));
        assert_eq!(crate::content_key(&value), number);
        assert_eq!(stored_key(&value), Some(number));
        let other = broken("the layout is not one");
        assert_eq!(crate::content_key(&other), stored_key(&other).expect("a stored number"));
    }

    #[test]
    fn a_flipped_pixel_byte_keeps_the_old_number_and_is_refused() {
        let value = pixels(&[1, 2, 3, 4, 5, 6], 2, 1, 6, Layout::Rgb, 16);
        let mut flipped = value.clone();
        *flipped.last_mut().expect("a byte") ^= 1;
        assert_eq!(crate::content_key(&flipped), crate::content_key(&value));
        let reason = decode(&flipped).unwrap_err();
        assert!(reason.contains("not made by `icons.pixels`"), "{reason}");
    }

    #[test]
    fn a_foreign_value_or_one_shorter_than_the_header_is_hashed_whole() {
        let foreign = b"hello".to_vec();
        assert_eq!(crate::content_key(&foreign), hash_of(&foreign[..]));
        let short = b"KPIX\x01\x00\x01\x02\x03\x04\x05\x06\x07".to_vec();
        assert_eq!(crate::content_key(&short), hash_of(&short[..]));
        assert_eq!(stored_key(&short), None);
    }

    #[test]
    fn equal_inputs_make_equal_values_and_equal_hashes() {
        let data = [1u8, 2, 3, 4, 5, 6];
        let (a, b) = (pixels(&data, 2, 1, 6, Layout::Rgb, 16), pixels(&data, 2, 1, 6, Layout::Rgb, 16));
        assert_eq!(a, b);
        assert_eq!(decode(&a).unwrap().hash, decode(&b).unwrap().hash);
        assert_ne!(decode(&a).unwrap().hash, decode(&pixels(&[9u8; 6], 2, 1, 6, Layout::Rgb, 16)).unwrap().hash);
    }

    #[test]
    fn a_stride_less_than_a_row_is_broken() {
        let reason = decode(&pixels(&[0u8; 12], 2, 2, 5, Layout::Rgb, 16)).unwrap_err();
        assert_eq!(reason, "the stride 5 is less than a row of 6 bytes");
    }

    #[test]
    fn data_shorter_than_the_rows_is_broken() {
        let reason = decode(&pixels(&[0u8; 13], 2, 2, 8, Layout::Rgb, 16)).unwrap_err();
        assert_eq!(reason, "the data has 13 bytes, 14 are needed");
    }

    #[test]
    fn a_size_outside_the_limits_is_broken() {
        for (w, h) in [(0, 1), (1, 0), (-3, 2), (2, -3), (4097, 1), (1, 4097), (i64::MAX, i64::MAX), (i64::MIN, 1)] {
            let reason = decode(&pixels(&[0u8; 64], w, h, 1 << 40, Layout::Rgb, 16)).unwrap_err();
            assert!(reason.contains("is not between 1 and 4096 pixels a side"), "{w} x {h}: {reason}");
        }
    }

    #[test]
    fn huge_and_negative_numbers_are_broken_or_pictures_and_never_panic() {
        let reason = decode(&pixels(&[0u8; 8], 1, 2, i64::MIN, Layout::Rgb, 1)).unwrap_err();
        assert!(reason.contains("stride"), "{reason}");
        let reason = decode(&pixels(&[0u8; 8], 1, 2, i64::MAX, Layout::Rgba, i64::MAX)).unwrap_err();
        assert!(reason.contains("data has 8 bytes"), "{reason}");
        assert_eq!(read(&pixels(&[0u8; 4], 1, 1, 4, Layout::Rgba, i64::MAX)).1, (1, 1));
    }

    #[test]
    fn a_broken_value_decodes_to_its_reason() {
        let value = broken("the layout is not one");
        assert_eq!(decode(&value).unwrap_err(), "the layout is not one");
    }

    #[test]
    fn bytes_that_icons_pixels_did_not_make_are_refused_with_that_reason() {
        for foreign in
            [&b""[..], b"hello", b"KPIX", b"KPIX\x02\x00", b"KPIX\x01\x09", b"KPIX\x01\x00\x01\x00\x00\x00\x00"]
        {
            let reason = decode(foreign).unwrap_err();
            assert!(reason.contains("not made by `icons.pixels`"), "{reason}");
        }
    }

    #[test]
    fn layout_tags_are_rgb_rgba_argb() {
        assert_eq!(Layout::from_tag(0), Some(Layout::Rgb));
        assert_eq!(Layout::from_tag(1), Some(Layout::Rgba));
        assert_eq!(Layout::from_tag(2), Some(Layout::Argb));
        assert_eq!(Layout::from_tag(3), None);
        assert_eq!(Layout::from_tag(i64::MIN), None);
    }

    #[test]
    fn a_long_reason_of_a_broken_picture_is_cut_at_a_character_before_the_limit() {
        // "a" then 150 two-byte letters: 301 bytes, and byte 200 is inside a letter, so the cut is at 199.
        let long = format!("a{}", "é".repeat(150));
        let value = broken(&long);
        let reason = match decode(&value) {
            Err(reason) => reason,
            Ok(_) => panic!("a broken value is not a picture"),
        };
        assert_eq!(reason.len(), 199, "cut before the limit, at the start of a letter");
        assert!(long.starts_with(&reason), "the cut reason is a prefix of the reason");
    }

    /// A PNG of `width` x `height` pixels of `color` and 8 bits a channel, whose rows are `data`.
    fn png_of(width: u32, height: u32, color: png::ColorType, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, width, height);
            encoder.set_color(color);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().expect("the header is written");
            writer.write_image_data(data).expect("the pixels are written");
        }
        out
    }

    #[test]
    fn png_keeps_the_pixels_of_an_opaque_picture() {
        let bytes = png_of(2, 1, png::ColorType::Rgb, &[1, 2, 3, 4, 5, 6]);
        let (full, kept, out) = read(&png(&bytes, 16));
        assert_eq!((full, kept), ((2, 1), (2, 1)));
        assert_eq!(out, vec![1, 2, 3, 255, 4, 5, 6, 255]);
    }

    #[test]
    fn png_premultiplies_a_half_transparent_pixel_once() {
        // Red at alpha 128: 255 * 128 / 255 rounds to 128 for the red channel, the others are 0 and alpha is kept.
        let bytes = png_of(1, 1, png::ColorType::Rgba, &[255, 0, 0, 128]);
        let (_, _, out) = read(&png(&bytes, 16));
        assert_eq!(out, vec![128, 0, 0, 128]);
    }

    #[test]
    fn png_is_scaled_down_once_to_the_side_with_its_proportions_kept() {
        // A constant picture stays the same colour whatever the average, so the kept pixels are exact.
        let data = [10, 20, 30].repeat(8);
        let bytes = png_of(4, 2, png::ColorType::Rgb, &data);
        let (full, kept, out) = read(&png(&bytes, 2));
        assert_eq!((full, kept), ((4, 2), (2, 1)));
        assert_eq!(out, vec![10, 20, 30, 255, 10, 20, 30, 255]);
    }

    #[test]
    fn png_cut_short_is_broken_with_its_reason() {
        let bytes = png_of(2, 2, png::ColorType::Rgb, &[7; 12]);
        let cut = &bytes[..bytes.len() - 10];
        let reason = decode(&png(cut, 16)).unwrap_err();
        assert!(reason.starts_with("broken PNG image"), "{reason}");
    }

    #[test]
    fn png_of_bytes_that_are_not_a_png_is_broken_with_its_reason() {
        let reason = decode(&png(b"hello", 16)).unwrap_err();
        assert_eq!(reason, "not a PNG image");
    }

    #[test]
    fn png_with_a_header_over_the_largest_side_is_broken_before_its_pixels_are_read() {
        // The header claims 5000 x 1000000 pixels and has no pixels at all: the size is refused, not decoded.
        let mut bytes = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
        bytes.extend(13u32.to_be_bytes());
        bytes.extend(b"IHDR");
        bytes.extend(5000u32.to_be_bytes());
        bytes.extend(1_000_000u32.to_be_bytes());
        bytes.extend([8, 2, 0, 0, 0, 0, 0, 0, 0]);
        let reason = decode(&png(&bytes, 16)).unwrap_err();
        assert_eq!(reason, "the size 5000 x 1000000 is not between 1 and 4096 pixels a side");
    }

    #[test]
    fn png_over_four_mebibytes_is_broken_before_it_is_read() {
        let bytes = vec![0u8; 4 * 1024 * 1024 + 1];
        let reason = decode(&png(&bytes, 16)).unwrap_err();
        assert_eq!(reason, "the PNG has 4194305 bytes, over 4 MiB");
    }
}

/// The largest picture of a clipboard entry, in pixels: a larger one is broken, not decoded (ADR 0115, #292).
pub const PREVIEW_PIXELS: u64 = 40_000_000;

/// The side of a clipboard preview, in pixels: a picture is shown at most this large on its longest side.
pub const PREVIEW_SIDE: i64 = 256;

/// The preview of a clipboard picture (ADR 0115, #292): `data` is a PNG, a JPEG or a WebP, and the value is the picture
/// scaled to at most `side` pixels on its longest side, as `pixels` encodes it for `Image`. The two numbers are the size of
/// the picture itself, in pixels. Anything else, a picture that cannot be decoded, and one with over `PREVIEW_PIXELS`
/// pixels, is a broken picture with its reason, and has the size 0 x 0. Nothing here panics.
pub fn preview(data: &[u8], side: i64) -> (Vec<u8>, u32, u32) {
    match preview_picture(data, side) {
        Ok(picture) => {
            let (width, height) = picture.full;
            (encode(&picture), width, height)
        }
        Err(reason) => (broken(&reason), 0, 0),
    }
}

/// The picture of a clipboard preview, or the reason it is broken.
fn preview_picture(data: &[u8], side: i64) -> Result<Picture, String> {
    const FORMATS: &str = "not a PNG, JPEG or WebP image";
    let over = |w: u64, h: u64| format!("the picture has {w} x {h} pixels, over 40 million");
    if let Some((width, height)) = crate::header_size(data) {
        if u64::from(width) * u64::from(height) > PREVIEW_PIXELS {
            return Err(over(u64::from(width), u64::from(height)));
        }
    }
    if !(data.starts_with(PNG_SIGNATURE_BYTES) || crate::formats::is_jpeg(data) || crate::formats::is_webp(data)) {
        return Err(FORMATS.to_string());
    }
    let picture = match crate::decode_unhashed(data)? {
        crate::Source::Raster(picture) => Arc::try_unwrap(picture).unwrap_or_else(|shared| (*shared).clone()),
        crate::Source::Vector(_) => return Err(FORMATS.to_string()),
    };
    let (width, height) = (u64::from(picture.full.0), u64::from(picture.full.1));
    if width * height > PREVIEW_PIXELS {
        return Err(over(width, height));
    }
    let (kept_w, kept_h) =
        kept_size(i128::from(picture.width), i128::from(picture.height), i128::from(side.max(1).min(PREVIEW_SIDE)));
    let pixels =
        scaled(picture.pixels, picture.width as usize, picture.height as usize, kept_w as usize, kept_h as usize);
    Ok(Picture { width: kept_w as u32, height: kept_h as u32, full: picture.full, pixels, hash: 0, mips: Vec::new() })
}

const PNG_SIGNATURE_BYTES: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

#[cfg(test)]
mod preview_tests {
    use super::*;

    fn png_of(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().expect("the header is written");
            let data: Vec<u8> = (0..width * height).flat_map(|_| [200u8, 30, 30, 255]).collect();
            writer.write_image_data(&data).expect("the pixels are written");
        }
        out
    }

    #[test]
    fn a_png_is_shown_at_most_256_pixels_a_side_and_its_size_is_the_picture_s_own() {
        let (value, width, height) = preview(&png_of(600, 300), PREVIEW_SIDE);
        assert_eq!((width, height), (600, 300), "the size is the picture's own");
        let picture = decode(&value).expect("the value is a picture");
        assert_eq!((picture.width, picture.height), (256, 128), "scaled to 256 on the longest side");
        assert_eq!(picture.full, (600, 300));
    }

    #[test]
    fn a_small_picture_is_not_scaled_up() {
        let (value, width, height) = preview(&png_of(3, 2), PREVIEW_SIDE);
        assert_eq!((width, height), (3, 2));
        assert_eq!(decode(&value).map(|p| (p.width, p.height)), Ok((3, 2)));
    }

    #[test]
    fn a_jpeg_and_a_webp_are_previews_too() {
        let jpeg = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/files/baseline.jpg"));
        let (value, width, height) = preview(jpeg, PREVIEW_SIDE);
        assert!(width > 0 && height > 0, "a JPEG has a size");
        assert!(decode(&value).is_ok(), "the value is a picture");
        let webp = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/files/lossy.webp"));
        let (value, width, height) = preview(webp, PREVIEW_SIDE);
        assert!(width > 0 && height > 0, "a WebP has a size");
        assert!(decode(&value).is_ok(), "the value is a picture");
    }

    #[test]
    fn bytes_that_are_no_picture_are_broken_with_their_reason_and_have_no_size() {
        let (value, width, height) = preview(b"hello", PREVIEW_SIDE);
        assert_eq!((width, height), (0, 0));
        assert_eq!(decode(&value).unwrap_err(), "not a PNG, JPEG or WebP image");
    }

    #[test]
    fn an_svg_is_not_a_clipboard_picture() {
        let (value, width, height) =
            preview(b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"4\" height=\"4\"/>", 256);
        assert_eq!((width, height), (0, 0));
        assert_eq!(decode(&value).unwrap_err(), "not a PNG, JPEG or WebP image");
    }

    #[test]
    fn a_png_with_over_40_million_pixels_is_broken_before_it_is_decoded() {
        // A signature and an IHDR chunk of 7000 x 6000 pixels: the header alone is read.
        let mut data = PNG_SIGNATURE_BYTES.to_vec();
        data.extend_from_slice(&13u32.to_be_bytes());
        data.extend_from_slice(b"IHDR");
        data.extend_from_slice(&7000u32.to_be_bytes());
        data.extend_from_slice(&6000u32.to_be_bytes());
        data.extend_from_slice(&[8, 6, 0, 0, 0]);
        data.extend_from_slice(&[0, 0, 0, 0]);
        let (value, width, height) = preview(&data, PREVIEW_SIDE);
        assert_eq!((width, height), (0, 0));
        assert_eq!(decode(&value).unwrap_err(), "the picture has 7000 x 6000 pixels, over 40 million");
    }
}
