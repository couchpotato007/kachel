//! Decodes the pictures of `Image` paints. Only PNG is read for now; the format is found from the content, not the name.

use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A decoded picture: its size in pixels and its pixels as premultiplied RGBA8, row by row from the top left.
/// `hash` identifies the pixels, so that a renderer can keep a texture per picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    pub hash: u64,
}

/// Decodes a picture from its bytes. Every PNG colour type and bit depth is read: low bit depths and palettes are expanded,
/// 16 bit channels keep their high byte, and a transparent colour or palette entry becomes alpha 0.
/// Anything else is an error: "not a PNG image" when the signature is missing, "broken PNG image" with the reason when the
/// file is cut short or corrupt.
pub fn decode(bytes: &[u8]) -> Result<Picture, String> {
    const SIGNATURE: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    if !bytes.starts_with(SIGNATURE) {
        return Err("not a PNG image".to_string());
    }
    let broken = |reason: String| format!("broken PNG image: {reason}");
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| broken(e.to_string()))?;
    let size = reader.output_buffer_size().ok_or_else(|| broken("image too large".to_string()))?;
    let mut buf = vec![0; size];
    let info = reader.next_frame(&mut buf).map_err(|e| broken(e.to_string()))?;
    buf.truncate(info.buffer_size());
    let (width, height) = (info.width, info.height);
    if width == 0 || height == 0 {
        return Err(broken("the image has no pixels".to_string()));
    }
    let pixels = match info.color_type {
        png::ColorType::Rgba => buf.chunks_exact(4).flat_map(|p| premultiply(p[0], p[1], p[2], p[3])).collect(),
        png::ColorType::Rgb => buf.chunks_exact(3).flat_map(|p| premultiply(p[0], p[1], p[2], 255)).collect(),
        png::ColorType::GrayscaleAlpha => {
            buf.chunks_exact(2).flat_map(|p| premultiply(p[0], p[0], p[0], p[1])).collect()
        }
        png::ColorType::Grayscale => buf.iter().flat_map(|&g| premultiply(g, g, g, 255)).collect(),
        png::ColorType::Indexed => return Err(broken("the palette was not expanded".to_string())),
    };
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (width, height, &pixels).hash(&mut hasher);
    Ok(Picture { width, height, pixels, hash: hasher.finish() })
}

/// Reads and decodes the picture of `path`: relative to `root`, the project root, or absolute (`Path::join` keeps an
/// absolute path as it is). The reason it cannot be used is the message: "the file is missing", the read error, or what
/// `decode` says.
pub fn read(root: &Path, path: &str) -> Result<Arc<Picture>, String> {
    let bytes = std::fs::read(root.join(path)).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => "the file is missing".to_string(),
        _ => format!("the file cannot be read: {e}"),
    })?;
    decode(&bytes).map(Arc::new)
}

/// What the picture of an `Image` path is at the moment: ready, or failed with the reason (M7, ADR 0079, #175).
#[derive(Debug, Clone, PartialEq)]
pub enum State {
    Ready(Arc<Picture>),
    Failed(String),
}

/// How a picture fills its box (`fit` of `Image`, #175): the variants of the prelude's `Fit`, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// The whole box, the picture's ratio given up.
    Stretch,
    /// The largest centred part of the picture with its own ratio that the box holds.
    Contain,
    /// The smallest part of the picture with its own ratio that fills the box; the rest is cut off.
    Cover,
}

impl Fit {
    /// The `Fit` of a variant tag (the order of the prelude's `Fit`); an unknown tag is `Stretch`.
    pub fn from_tag(tag: u64) -> Fit {
        match tag {
            1 => Fit::Contain,
            2 => Fit::Cover,
            _ => Fit::Stretch,
        }
    }

    /// The name of the variant, as the scene shows it.
    pub fn name(self) -> &'static str {
        match self {
            Fit::Stretch => "Stretch",
            Fit::Contain => "Contain",
            Fit::Cover => "Cover",
        }
    }
}

/// The pictures of a running program, by the path as written in `Image(PATH)` (#175). The fixed paths are the pictures the
/// checker read; any other path is read on its first request, from the project root or as an absolute path, and kept.
/// Nothing is freed or reloaded yet (#177).
pub struct Images {
    root: PathBuf,
    pictures: HashMap<String, State>,
}

impl Images {
    /// The loader of the project at `root`, with the pictures the checker read for the fixed paths.
    pub fn new(root: PathBuf, fixed: &BTreeMap<String, Arc<Picture>>) -> Images {
        let pictures = fixed.iter().map(|(path, picture)| (path.clone(), State::Ready(picture.clone()))).collect();
        Images { root, pictures }
    }

    /// The state of the picture at `path`; a path that is read for the first time is read now.
    pub fn get(&mut self, path: &str) -> State {
        if let Some(state) = self.pictures.get(path) {
            return state.clone();
        }
        let state = match read(&self.root, path) {
            Ok(picture) => State::Ready(picture),
            Err(reason) => State::Failed(reason),
        };
        self.pictures.insert(path.to_string(), state.clone());
        state
    }
}

/// One straight pixel as premultiplied RGBA8, rounded to the nearest value.
fn premultiply(r: u8, g: u8, b: u8, a: u8) -> [u8; 4] {
    let mul = |c: u8| ((c as u32 * a as u32 + 127) / 255) as u8;
    [mul(r), mul(g), mul(b), a]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encodes a PNG of the given colour type and depth, with an optional palette and transparency (tRNS).
    fn encode(
        width: u32,
        height: u32,
        color: png::ColorType,
        depth: png::BitDepth,
        data: &[u8],
        setup: impl FnOnce(&mut png::Encoder<&mut Vec<u8>>),
    ) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(color);
        encoder.set_depth(depth);
        setup(&mut encoder);
        encoder.write_header().expect("header").write_image_data(data).expect("data");
        out
    }

    fn plain(width: u32, height: u32, color: png::ColorType, depth: png::BitDepth, data: &[u8]) -> Vec<u8> {
        encode(width, height, color, depth, data, |_| {})
    }

    #[test]
    fn rgba8_is_premultiplied() {
        // Half transparent red and an opaque blue: the colours are multiplied by the alpha, the alpha stays.
        let bytes = plain(2, 1, png::ColorType::Rgba, png::BitDepth::Eight, &[255, 0, 0, 128, 0, 0, 255, 255]);
        let picture = decode(&bytes).expect("a valid picture");
        assert_eq!((picture.width, picture.height), (2, 1));
        assert_eq!(picture.pixels, vec![128, 0, 0, 128, 0, 0, 255, 255]);
    }

    #[test]
    fn rgb8_is_opaque() {
        let bytes = plain(1, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[10, 20, 30]);
        assert_eq!(decode(&bytes).expect("a valid picture").pixels, vec![10, 20, 30, 255]);
    }

    #[test]
    fn gray_and_gray_alpha_are_expanded_to_all_channels() {
        let gray = plain(2, 1, png::ColorType::Grayscale, png::BitDepth::Eight, &[100, 200]);
        assert_eq!(decode(&gray).expect("a valid picture").pixels, vec![100, 100, 100, 255, 200, 200, 200, 255]);
        let gray_alpha = plain(1, 1, png::ColorType::GrayscaleAlpha, png::BitDepth::Eight, &[200, 51]);
        // 200 at a fifth of the opacity: 200 * 51 / 255 = 40.
        assert_eq!(decode(&gray_alpha).expect("a valid picture").pixels, vec![40, 40, 40, 51]);
    }

    #[test]
    fn low_bit_depth_gray_is_scaled_to_eight_bits() {
        // Four 1-bit pixels, 1 0 1 1, and four 2-bit pixels 0 1 2 3 (packed one row each).
        let one_bit = plain(4, 1, png::ColorType::Grayscale, png::BitDepth::One, &[0b1011_0000]);
        let pixels = decode(&one_bit).expect("a valid picture").pixels;
        assert_eq!(pixels.chunks(4).map(|p| p[0]).collect::<Vec<_>>(), vec![255, 0, 255, 255]);
        let two_bit = plain(4, 1, png::ColorType::Grayscale, png::BitDepth::Two, &[0b00_01_10_11]);
        let pixels = decode(&two_bit).expect("a valid picture").pixels;
        assert_eq!(pixels.chunks(4).map(|p| p[0]).collect::<Vec<_>>(), vec![0, 85, 170, 255]);
    }

    #[test]
    fn sixteen_bit_channels_keep_their_high_byte() {
        let bytes =
            plain(1, 1, png::ColorType::Rgba, png::BitDepth::Sixteen, &[0x80, 0x01, 0xff, 0xff, 0, 0, 0xff, 0xff]);
        assert_eq!(decode(&bytes).expect("a valid picture").pixels, vec![0x80, 0xff, 0, 255]);
    }

    #[test]
    fn palette_is_expanded_and_its_transparent_entry_is_alpha_zero() {
        // Index 0 is opaque red, index 1 is green and transparent (tRNS).
        let bytes = encode(2, 1, png::ColorType::Indexed, png::BitDepth::Eight, &[0, 1], |e| {
            e.set_palette(vec![255, 0, 0, 0, 255, 0]);
            e.set_trns(vec![255, 0]);
        });
        assert_eq!(decode(&bytes).expect("a valid picture").pixels, vec![255, 0, 0, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn rgb_colour_key_is_transparent() {
        // The colour key (tRNS) is pure green: that pixel is alpha 0, the others stay opaque.
        let bytes = encode(2, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[0, 255, 0, 9, 9, 9], |e| {
            // The key as 16 bit values per channel, R G B: pure green.
            e.set_trns(vec![0, 0, 0, 255, 0, 0]);
        });
        let pixels = decode(&bytes).expect("a valid picture").pixels;
        assert_eq!(pixels, vec![0, 0, 0, 0, 9, 9, 9, 255]);
    }

    #[test]
    fn a_file_that_is_not_png_is_refused() {
        assert_eq!(decode(b"GIF89a....").unwrap_err(), "not a PNG image");
        assert_eq!(decode(&[]).unwrap_err(), "not a PNG image");
    }

    #[test]
    fn a_cut_short_png_is_broken_with_its_reason() {
        let bytes = plain(4, 4, png::ColorType::Rgba, png::BitDepth::Eight, &[7; 64]);
        let error = decode(&bytes[..bytes.len() / 2]).unwrap_err();
        assert!(error.starts_with("broken PNG image: "), "{error}");
    }

    /// A directory of its own under the temporary directory, removed when the test ends.
    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Dir {
            let dir = std::env::temp_dir().join(format!("kachel-image-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("a directory");
            Dir(dir)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn fit_tags_follow_the_prelude_order() {
        assert_eq!([Fit::from_tag(0), Fit::from_tag(1), Fit::from_tag(2)], [Fit::Stretch, Fit::Contain, Fit::Cover]);
        assert_eq!(Fit::from_tag(9), Fit::Stretch);
        assert_eq!(Fit::Cover.name(), "Cover");
    }

    #[test]
    fn a_fixed_path_is_ready_without_reading_the_disk() {
        let picture = decode(&plain(1, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[1, 2, 3])).expect("a picture");
        let fixed = BTreeMap::from([("start.png".to_string(), Arc::new(picture.clone()))]);
        // The root does not exist: only the checker's picture can be ready.
        let mut images = Images::new(PathBuf::from("/nonexistent-kachel-root"), &fixed);
        match images.get("start.png") {
            State::Ready(p) => assert_eq!(*p, picture),
            State::Failed(reason) => panic!("the fixed picture failed: {reason}"),
        }
    }

    #[test]
    fn a_computed_path_is_read_from_the_root_once_and_kept() {
        let dir = Dir::new("computed");
        let bytes = plain(1, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[9, 8, 7]);
        std::fs::write(dir.0.join("made.png"), &bytes).expect("the file");
        let mut images = Images::new(dir.0.clone(), &BTreeMap::new());
        let State::Ready(first) = images.get("made.png") else { panic!("the file is ready") };
        // Removing the file does not matter: the picture is kept.
        std::fs::remove_file(dir.0.join("made.png")).expect("removed");
        let State::Ready(second) = images.get("made.png") else { panic!("the picture is kept") };
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(first.pixels, vec![9, 8, 7, 255]);
    }

    #[test]
    fn an_absolute_path_is_read_as_it_is() {
        let dir = Dir::new("absolute");
        let file = dir.0.join("abs.png");
        std::fs::write(&file, plain(1, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[1, 1, 1])).expect("the file");
        let mut images = Images::new(PathBuf::from("/nonexistent-kachel-root"), &BTreeMap::new());
        let path = file.to_str().expect("a UTF-8 path");
        assert!(matches!(images.get(path), State::Ready(_)));
    }

    #[test]
    fn a_missing_or_broken_computed_path_fails_with_its_reason() {
        let dir = Dir::new("failed");
        std::fs::write(dir.0.join("text.png"), b"text").expect("the file");
        let mut images = Images::new(dir.0.clone(), &BTreeMap::new());
        assert!(matches!(images.get("gone.png"), State::Failed(r) if r == "the file is missing"));
        assert!(matches!(images.get("text.png"), State::Failed(r) if r == "not a PNG image"));
    }

    #[test]
    fn equal_pixels_have_equal_hashes_and_other_pixels_do_not() {
        let a = decode(&plain(1, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[1, 2, 3])).expect("a");
        let b = decode(&plain(1, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[1, 2, 3])).expect("b");
        let c = decode(&plain(1, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[1, 2, 4])).expect("c");
        assert_eq!(a.hash, b.hash);
        assert_ne!(a.hash, c.hash);
    }
}
