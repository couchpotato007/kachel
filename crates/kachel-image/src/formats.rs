//! The pictures of cameras and the web: JPEG and WebP (ADR 0091), as premultiplied RGBA8 like a PNG. The pixels are taken
//! as sRGB; an embedded color profile is not applied.

use std::io::Cursor;
use std::panic::{catch_unwind, AssertUnwindSafe};

use zune_core::bytestream::ZCursor;
use zune_core::colorspace::ColorSpace;
use zune_core::options::DecoderOptions;

use crate::{premultiply, unhashed, Picture};

/// The largest side of a JPEG or WebP in pixels: the largest a lossy WebP can have, and what the JPEG decoder takes. It
/// keeps a damaged header from asking for all the memory there is.
const MAX_SIDE: usize = 16384;

/// Whether the file is a JPEG by its first bytes.
pub(crate) fn is_jpeg(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xff, 0xd8, 0xff])
}

/// Whether the file is a WebP by its first bytes.
pub(crate) fn is_webp(bytes: &[u8]) -> bool {
    bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP")
}

/// Runs a decoder of the format `name` (`JPEG`): its error and its panic are "broken NAME image: " and the reason. The file
/// comes from anywhere, and a defect of a decoder must not end the shell.
fn guarded(name: &str, decode: impl FnOnce() -> Result<Picture, String>) -> Result<Picture, String> {
    catch_unwind(AssertUnwindSafe(decode))
        .unwrap_or_else(|_| Err("the decoder failed".to_string()))
        .map_err(|reason| format!("broken {name} image: {reason}"))
}

/// The width and the height that the header of a JPEG says, read by the decoder's header pass only: no pixel is made.
/// None when the header cannot be read (the decoder then judges the file, as `decode_jpeg` does).
pub(crate) fn jpeg_header_size(bytes: &[u8]) -> Option<(u32, u32)> {
    catch_unwind(AssertUnwindSafe(|| {
        let max = usize::from(u16::MAX);
        let options = DecoderOptions::default().set_max_width(max).set_max_height(max);
        let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), options);
        decoder.decode_headers().ok()?;
        let (width, height) = decoder.dimensions()?;
        Some((u32::try_from(width).ok()?, u32::try_from(height).ok()?))
    }))
    .ok()
    .flatten()
}

/// Decodes a JPEG: baseline or progressive, color, grey or CMYK, set upright by the orientation in its EXIF data. Small
/// damage is passed over, as browsers do, but a file that is cut short is broken.
pub(crate) fn decode_jpeg(bytes: &[u8]) -> Result<Picture, String> {
    guarded("JPEG", || {
        if !has_end(bytes) {
            return Err("the file is cut short".to_string());
        }
        let options = DecoderOptions::default()
            .set_max_width(MAX_SIDE)
            .set_max_height(MAX_SIDE)
            .jpeg_set_out_colorspace(ColorSpace::RGBA);
        let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), options);
        decoder.decode_headers().map_err(|e| e.to_string())?;
        // The decoder mixes up the pixels of a CMYK file when it writes RGBA; its RGB is right.
        let four = decoder.info().is_some_and(|info| info.components == 4);
        if four {
            // A new decoder: `set_options` keeps the conversion that the first one chose.
            let options = options.jpeg_set_out_colorspace(ColorSpace::RGB);
            decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), options);
        }
        let mut pixels = decoder.decode().map_err(|e| e.to_string())?;
        if four {
            pixels = pixels.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect();
        }
        let (width, height) = decoder.dimensions().ok_or("the image has no size")?;
        // The decoder keeps the color space of a file whose channels it cannot turn into RGBA.
        if width == 0 || height == 0 || pixels.len() != width * height * 4 {
            return Err("its color channels are not supported".to_string());
        }
        let orientation = decoder.exif().map_or(1, |exif| orientation(exif));
        let (width, height, pixels) = upright(width, height, pixels, orientation);
        Ok(unhashed(width as u32, height as u32, pixels))
    })
}

/// Whether a JPEG has its end marker after the start of its pixels. The segments before the pixels are skipped by their
/// length, because the small picture in the EXIF data has an end marker of its own.
fn has_end(bytes: &[u8]) -> bool {
    let mut at = 2;
    loop {
        match bytes.get(at..at + 2) {
            Some([0xff, 0xda]) => break,
            // Fill bytes before a marker.
            Some([0xff, 0xff]) => at += 1,
            Some([0xff, _]) => match bytes.get(at + 2..at + 4) {
                Some(&[high, low]) => at += 2 + usize::from(u16::from_be_bytes([high, low])),
                _ => return false,
            },
            // Bytes that belong to no segment: the decoder says what it thinks of them.
            Some(_) => at += 1,
            None => return false,
        }
    }
    bytes[at..].windows(2).any(|pair| pair == [0xff, 0xd9])
}

/// The orientation (1 to 8) in EXIF data, which is a TIFF file: tag 0x0112 of its first directory. 1, upright, when there
/// is none or the data is damaged.
fn orientation(exif: &[u8]) -> u16 {
    fn find(exif: &[u8]) -> Option<u16> {
        let little = match exif.get(..2)? {
            b"II" => true,
            b"MM" => false,
            _ => return None,
        };
        let short = |at: usize| -> Option<u16> {
            let two = exif.get(at..at.checked_add(2)?)?.try_into().ok()?;
            Some(if little { u16::from_le_bytes(two) } else { u16::from_be_bytes(two) })
        };
        let long = |at: usize| -> Option<usize> {
            let four = exif.get(at..at.checked_add(4)?)?.try_into().ok()?;
            Some(if little { u32::from_le_bytes(four) } else { u32::from_be_bytes(four) } as usize)
        };
        let directory = long(4)?;
        let entries = usize::from(short(directory)?);
        let entry = (0..entries).map(|n| directory + 2 + n * 12).find(|&at| short(at) == Some(0x0112))?;
        short(entry + 8)
    }
    find(exif).filter(|n| (1..=8).contains(n)).unwrap_or(1)
}

/// The picture of `width` x `height` RGBA pixels set upright: `orientation` says how it is stored, as EXIF counts (3: upside
/// down, 6: turn it clockwise, 8: turn it the other way, the even ones and 5, 7 mirrored).
fn upright(width: usize, height: usize, pixels: Vec<u8>, orientation: u16) -> (usize, usize, Vec<u8>) {
    if orientation <= 1 {
        return (width, height, pixels);
    }
    let (w, h) = if orientation >= 5 { (height, width) } else { (width, height) };
    let mut out = Vec::with_capacity(pixels.len());
    for y in 0..h {
        for x in 0..w {
            // The stored pixel that is shown at (x, y).
            let (sx, sy) = match orientation {
                2 => (width - 1 - x, y),
                3 => (width - 1 - x, height - 1 - y),
                4 => (x, height - 1 - y),
                5 => (y, x),
                6 => (y, height - 1 - x),
                7 => (width - 1 - y, height - 1 - x),
                _ => (width - 1 - y, x),
            };
            let at = (sy * width + sx) * 4;
            out.extend_from_slice(&pixels[at..at + 4]);
        }
    }
    (w, h, out)
}

/// Decodes a WebP: lossy or lossless, with or without alpha. An animated one is refused.
pub(crate) fn decode_webp(bytes: &[u8]) -> Result<Picture, String> {
    let animated = std::cell::Cell::new(false);
    let result = guarded("WebP", || {
        let mut decoder = image_webp::WebPDecoder::new(Cursor::new(bytes)).map_err(|e| webp_reason(&e))?;
        if decoder.is_animated() {
            animated.set(true);
            return Err(String::new());
        }
        let (width, height) = decoder.dimensions();
        if width as usize > MAX_SIDE || height as usize > MAX_SIDE {
            return Err(format!("{width} x {height} pixels, the largest side is {MAX_SIDE}"));
        }
        let size = decoder.output_buffer_size().ok_or("the image is too large")?;
        let mut buf = vec![0; size];
        decoder.read_image(&mut buf).map_err(|e| webp_reason(&e))?;
        let pixels = if decoder.has_alpha() {
            buf.as_chunks::<4>().0.iter().flat_map(|p| premultiply(p[0], p[1], p[2], p[3])).collect()
        } else {
            buf.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect()
        };
        Ok(unhashed(width, height, pixels))
    });
    if animated.get() {
        return Err("an animated WebP image is not supported".to_string());
    }
    result
}

/// Why a WebP cannot be decoded.
fn webp_reason(error: &image_webp::DecodingError) -> String {
    match error {
        image_webp::DecodingError::IoError(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
            "the file is cut short".to_string()
        }
        _ => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{decode, Source};

    macro_rules! file {
        ($name:literal) => {
            include_bytes!(concat!("../tests/files/", $name)).as_slice()
        };
    }

    /// The four quarters of the test picture: top left, top right, bottom left, bottom right.
    const QUARTERS: [[u8; 3]; 4] = [[0xe0, 0x30, 0x30], [0x30, 0xc0, 0x40], [0x30, 0x50, 0xe0], [0xf0, 0xd0, 0x20]];

    /// The picture is 48 x 32, and the middle of each quarter has its color (times `alpha`), as near as a lossy file is.
    fn shows_the_quarters(name: &str, bytes: &[u8], alpha: u8, near: i32) {
        let Ok(Source::Raster(picture)) = decode(bytes) else { panic!("{name}: {:?}", decode(bytes)) };
        assert_eq!((picture.width, picture.height), (48, 32), "{name}");
        for (n, color) in QUARTERS.iter().enumerate() {
            let (x, y) = (12 + 24 * (n % 2), 8 + 16 * (n / 2));
            let pixel = &picture.pixels[(y * 48 + x) * 4..][..4];
            let expected = premultiply(color[0], color[1], color[2], alpha);
            for channel in 0..4 {
                let off = (i32::from(pixel[channel]) - i32::from(expected[channel])).abs();
                assert!(off <= near, "{name}, quarter {n}: {pixel:?}, expected {expected:?}");
            }
        }
    }

    #[test]
    fn every_kind_of_jpeg_and_webp_shows_the_picture() {
        shows_the_quarters("baseline", file!("baseline.jpg"), 255, 6);
        shows_the_quarters("progressive", file!("progressive.jpg"), 255, 6);
        shows_the_quarters("turned", file!("turned.jpg"), 255, 6);
        shows_the_quarters("lossy", file!("lossy.webp"), 255, 8);
        shows_the_quarters("lossless", file!("lossless.webp"), 255, 0);
        shows_the_quarters("alpha", file!("alpha.webp"), 128, 6);
        shows_the_quarters("alpha_lossless", file!("alpha_lossless.webp"), 128, 1);
    }

    #[test]
    fn a_grey_jpeg_is_grey_and_a_cmyk_one_has_its_colors() {
        let Ok(Source::Raster(gray)) = decode(file!("gray.jpg")) else { panic!("the grey file is read") };
        assert!(gray.pixels.chunks_exact(4).all(|p| p[0] == p[1] && p[1] == p[2] && p[3] == 255));
        assert_eq!((gray.width, gray.height), (48, 32));
        shows_the_quarters("cmyk", file!("cmyk.jpg"), 255, 12);
    }

    #[test]
    fn a_cut_file_is_broken_and_an_animated_one_is_refused() {
        assert_eq!(decode(file!("cut.jpg")).unwrap_err(), "broken JPEG image: the file is cut short");
        assert_eq!(decode(file!("cut.webp")).unwrap_err(), "broken WebP image: the file is cut short");
        assert_eq!(decode(file!("animated.webp")).unwrap_err(), "an animated WebP image is not supported");
    }

    /// A file cut anywhere, or with one byte changed, is a picture or a reason of one line, never a panic.
    #[test]
    fn a_damaged_file_never_panics() {
        for file in [file!("baseline.jpg"), file!("progressive.jpg"), file!("turned.jpg"), file!("alpha.webp")] {
            for at in 0..file.len() {
                let mut changed = file.to_vec();
                changed[at] ^= 0xff;
                for bytes in [&file[..at], &changed] {
                    if let Err(reason) = decode(bytes) {
                        assert!(!reason.contains('\n') && !reason.contains("the decoder failed"), "{at}: {reason}");
                    }
                }
            }
        }
    }

    /// The picture `ab/cd/ef` (2 wide, 3 high) is stored in each of the eight ways, and is shown upright.
    #[test]
    fn each_orientation_is_set_upright() {
        let stored: [(usize, &str); 8] = [
            (2, "abcdef"),
            (2, "badcfe"),
            (2, "fedcba"),
            (2, "efcdab"),
            (3, "acebdf"),
            (3, "bdface"),
            (3, "fdbeca"),
            (3, "ecafdb"),
        ];
        for (n, (width, letters)) in stored.iter().enumerate() {
            let pixels: Vec<u8> = letters.bytes().flat_map(|b| [b; 4]).collect();
            let (w, h, out) = upright(*width, 6 / width, pixels, n as u16 + 1);
            let shown: String = out.chunks_exact(4).map(|p| p[0] as char).collect();
            assert_eq!((w, h, shown.as_str()), (2, 3, "abcdef"), "orientation {}", n + 1);
        }
    }

    #[test]
    fn the_orientation_is_read_in_both_byte_orders_and_damage_is_upright() {
        let little = b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0";
        let big = b"MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x08\0\0";
        assert_eq!((orientation(little), orientation(big)), (6, 8));
        for cut in 0..little.len() - 3 {
            assert_eq!(orientation(&little[..cut]), 1, "cut at {cut}");
        }
        assert_eq!(orientation(b"MM\0\x2a\xff\xff\xff\xff"), 1);
    }
}
