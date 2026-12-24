//! Decodes the files of `Image` paints: the pixels of a PNG, JPEG or WebP, or an SVG with its natural size (M7, ADR 0079,
//! ADR 0091). The format is found from the content, not the name.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;

mod formats;
mod rasterizer;
mod worker;
pub use rasterizer::{RasterTask, Rastered};
pub use worker::{Done, ReadPath, Task, Worker};

use resvg::{tiny_skia, usvg};

/// A decoded picture: its size in pixels and its pixels as premultiplied RGBA8, row by row from the top left.
/// `hash` identifies the pixels, so that a renderer can keep a texture per picture.
#[derive(Debug, Clone)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    pub hash: u64,
    /// The mip levels below the picture (`mip_levels_below`), made by the worker of a computed picture (M7-12). Empty
    /// for the other pictures, whose levels the renderer makes.
    pub mips: Vec<(u32, u32, Vec<u8>)>,
}

/// A picture is the same as another of the same size and hash: the pixels and the levels are not compared again
/// (M7-12).
impl PartialEq for Picture {
    fn eq(&self, other: &Picture) -> bool {
        self.width == other.width && self.height == other.height && self.hash == other.hash
    }
}

impl Eq for Picture {}

/// A file of an `Image` paint, by its content: the pixels of a PNG, JPEG or WebP, or an SVG parsed with its natural size (#176).
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    Raster(Arc<Picture>),
    Vector(Arc<Vector>),
}

/// An SVG parsed with its natural size in logical pixels. It is rasterised at the size it is shown, by `raster`. An SVG
/// reads nothing outside its own file: an `<image>` is not drawn, and there is no font for `<text>`, which draws
/// nothing.
pub struct Vector {
    tree: usvg::Tree,
    pub width: f32,
    pub height: f32,
    /// Identifies the bytes of the file.
    pub hash: u64,
}

impl Vector {
    /// Parses an SVG. The reason it cannot be used is "broken SVG image: " and what the parser says.
    pub fn parse(bytes: &[u8]) -> Result<Vector, String> {
        let none = usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _, _| None),
            resolve_string: Box::new(|_, _, _| None),
        };
        let resolvers = usvg::Resolvers { image_href: none };
        let tree = usvg::Tree::from_data(bytes, &usvg::Options::default(), &resolvers)
            .map_err(|e| format!("broken SVG image: {e}"))?;
        let size = tree.size();
        Ok(Vector { tree, width: size.width(), height: size.height(), hash: hash_of(bytes) })
    }

    /// The SVG drawn at `width` x `height` pixels, stretched to them: a premultiplied RGBA8 picture. None when the size
    /// is empty or too large for a pixmap, or when the rasteriser panics.
    pub fn raster(&self, width: u32, height: u32) -> Option<Picture> {
        let mut pixmap = tiny_skia::Pixmap::new(width, height)?;
        let scale = tiny_skia::Transform::from_scale(width as f32 / self.width, height as f32 / self.height);
        // A defect of the rasteriser must not end the shell: the picture is not drawn then.
        catch_unwind(AssertUnwindSafe(|| resvg::render(&self.tree, scale, &mut pixmap.as_mut()))).ok()?;
        Some(picture(width, height, pixmap.take()))
    }
}

impl std::fmt::Debug for Vector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Vector")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("hash", &self.hash)
            .finish()
    }
}

impl PartialEq for Vector {
    fn eq(&self, other: &Vector) -> bool {
        self.hash == other.hash && self.width == other.width && self.height == other.height
    }
}

const PNG_SIGNATURE: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// What a file is that no decoder takes.
const UNKNOWN_FORMAT: &str = "not a PNG, JPEG, WebP or SVG image";

/// Decodes a file from its content: a PNG, a JPEG, a WebP, or an SVG when the text starts with `<` (after white space and
/// a byte order mark). Anything else is `UNKNOWN_FORMAT`. The name of the file is not looked at.
pub fn decode(bytes: &[u8]) -> Result<Source, String> {
    if bytes.starts_with(PNG_SIGNATURE) {
        return decode_png(bytes).map(|p| Source::Raster(Arc::new(p)));
    }
    if formats::is_jpeg(bytes) {
        return formats::decode_jpeg(bytes).map(|p| Source::Raster(Arc::new(p)));
    }
    if formats::is_webp(bytes) {
        return formats::decode_webp(bytes).map(|p| Source::Raster(Arc::new(p)));
    }
    let text = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    if text.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'<') {
        return Vector::parse(bytes).map(|v| Source::Vector(Arc::new(v)));
    }
    Err(UNKNOWN_FORMAT.to_string())
}

/// Decodes a picture from its bytes. Every PNG colour type and bit depth is read: low bit depths and palettes are expanded,
/// 16 bit channels keep their high byte, and a transparent colour or palette entry becomes alpha 0.
/// Anything else is an error: "not a PNG image" when the signature is missing, "broken PNG image" with the reason when the
/// file is cut short or corrupt.
pub fn decode_png(bytes: &[u8]) -> Result<Picture, String> {
    if !bytes.starts_with(PNG_SIGNATURE) {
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
    Ok(picture(width, height, pixels))
}

/// A picture of these pixels, with the hash of its size and pixels.
fn picture(width: u32, height: u32, pixels: Vec<u8>) -> Picture {
    let hash = hash_of(&(width, height, &pixels));
    Picture { width, height, pixels, hash, mips: Vec::new() }
}

/// The mip levels of a picture of `width` x `height` pixels, premultiplied RGBA8 (`pixels`): the picture itself, then
/// each level halves both sides, rounding down and to at least 1 pixel, and averages the 2 x 2 pixels above it,
/// premultiplied and rounded to the nearest value, until the level is 1 x 1. An odd last row or column is left out of
/// the next level, as the GPU's own mip chains leave it out. Each level is `(width, height, pixels)`.
pub fn mip_levels(width: u32, height: u32, pixels: &[u8]) -> Vec<(u32, u32, Vec<u8>)> {
    let mut levels = vec![(width, height, pixels.to_vec())];
    levels.extend(mip_levels_below(width, height, pixels));
    levels
}

/// The mip levels below a picture of `width` x `height` pixels: `mip_levels` without the picture itself, which a
/// picture does not hold twice (M7-12). Empty for a picture of 1 x 1 pixel.
pub fn mip_levels_below(width: u32, height: u32, pixels: &[u8]) -> Vec<(u32, u32, Vec<u8>)> {
    let mut levels: Vec<(u32, u32, Vec<u8>)> = Vec::new();
    let (mut w, mut h) = (width, height);
    while !(w == 1 && h == 1) {
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let src: &[u8] = levels.last().map_or(pixels, |(_, _, src)| src);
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
        (w, h) = (nw, nh);
    }
    levels
}

fn hash_of<T: Hash + ?Sized>(value: &T) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// Reads and decodes the file at `path`: relative to `root`, the project root, or absolute (`Path::join` keeps an
/// absolute path as it is). The reason it cannot be used is the message: "the file is missing", the read error, or what
/// `decode` says.
pub fn read(root: &Path, path: &str) -> Result<Source, String> {
    let file = std::fs::File::open(root.join(path)).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => "the file is missing".to_string(),
        _ => format!("the file cannot be read: {e}"),
    })?;
    // One byte more than the limit tells a file that is too large from one that is exactly at it.
    use std::io::Read;
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).map_err(|e| format!("the file cannot be read: {e}"))?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(format!("the file is larger than {} MiB", MAX_FILE_BYTES >> 20));
    }
    decode(&bytes)
}

/// The largest file an image is read from: 64 MiB. A larger one is an error of the picture, not a read without end.
pub const MAX_FILE_BYTES: u64 = 64 << 20;

/// What the picture of an `Image` path is at the moment: being read by the worker (`Loading`), ready, or failed with
/// the reason (M7, ADR 0079, #175, #177).
#[derive(Debug, Clone, PartialEq)]
pub enum State {
    Loading,
    Ready(Source),
    Failed(String),
}

/// A picture that the worker read for a program (`Images::take_loaded`): its path, and the reason it failed, if it did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded {
    pub path: String,
    pub failed: Option<String>,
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

/// The pictures of a running program, by the path as written in `Image(PATH)` (#175). The fixed paths are the pictures
/// the checker read and are ready at once. A computed path is read by the worker thread on its first request, one at a
/// time (#177): the request gives `Loading`, and the result is taken with `take_loaded`, which the program makes after
/// the worker wakes its loop. Nothing is freed yet.
pub struct Images {
    root: PathBuf,
    /// The largest side of a texture the device has, once the render side knows it (`set_texture_limit`).
    texture_limit: Option<u32>,
    pictures: HashMap<String, State>,
    /// The fixed pictures, as the checker read them: a freed one is ready again from here.
    fixed: BTreeMap<String, Source>,
    /// The worker that reads the computed paths; it has no thread until the first read.
    worker: Worker<ReadPath>,
    /// The computed paths whose result the loader waits for: asked for the first time, or read again after a change of
    /// their file (M7-12). A result for a path that is not in it is a duplicate, and is dropped.
    asked: HashSet<String>,
}

impl Images {
    /// The loader of the project at `root`, with the pictures the checker read for the fixed paths.
    pub fn new(root: PathBuf, fixed: &BTreeMap<String, Source>) -> Images {
        let pictures = fixed.iter().map(|(path, source)| (path.clone(), State::Ready(source.clone()))).collect();
        Images {
            root,
            texture_limit: None,
            pictures,
            fixed: fixed.clone(),
            worker: Worker::new(),
            asked: HashSet::new(),
        }
    }

    /// Connects the loader to the loop of its program: `jobs` counts the reads in flight (the loop waits while it is
    /// not zero) and `wake` is called on the worker thread after each read.
    pub fn connect(&mut self, jobs: Arc<AtomicUsize>, wake: Arc<dyn Fn() + Send + Sync>) {
        self.worker.connect(jobs, wake);
    }

    /// The state of the picture at `path`. A path that is not known is asked of the worker now, and is `Loading` until
    /// its result is taken (`take_loaded`).
    pub fn get(&mut self, path: &str) -> State {
        if let Some(state) = self.pictures.get(path) {
            return state.clone();
        }
        if let Some(source) = self.fixed.get(path) {
            let state = State::Ready(source.clone());
            self.pictures.insert(path.to_string(), state.clone());
            return state;
        }
        self.pictures.insert(path.to_string(), State::Loading);
        self.request(path);
        State::Loading
    }

    /// Asks the worker for the file of `path`, and waits for its result.
    fn request(&mut self, path: &str) {
        self.asked.insert(path.to_string());
        self.worker.request(ReadPath { root: self.root.clone(), path: path.to_string() });
    }

    /// Reads the file of the computed `path` again, as its file changed (M7-12). A picture that is shown stays shown
    /// until the new one is there: its state is not `Loading` in between. A fixed or unknown path is not read.
    pub fn reread(&mut self, path: &str) {
        if self.pictures.contains_key(path) && !self.fixed.contains_key(path) {
            self.request(path);
        }
    }

    /// Takes the results of the worker: the pictures that were read are ready or failed now, and a read again replaces
    /// the picture it was read for. Returns them in the order the results came, with the reason of a failure.
    pub fn take_loaded(&mut self) -> Vec<Loaded> {
        let mut loaded = Vec::new();
        for done in self.worker.take_done() {
            if !self.asked.remove(&done.path) {
                continue;
            }
            let Some(state) = self.pictures.get_mut(&done.path) else {
                continue;
            };
            let outcome = match done.result {
                Ok(source) => match self.texture_limit.and_then(|limit| over_limit(&source, limit)) {
                    Some(reason) => Err(reason),
                    None => Ok(source),
                },
                Err(reason) => Err(reason),
            };
            let failed = outcome.as_ref().err().cloned();
            *state = match outcome {
                Ok(source) => State::Ready(source),
                Err(reason) => State::Failed(reason),
            };
            loaded.push(Loaded { path: done.path, failed });
        }
        loaded
    }

    /// The root of the project: the computed paths are relative to it, unless they are absolute.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The fixed paths, as written in the program.
    pub fn fixed_paths(&self) -> impl Iterator<Item = &str> {
        self.fixed.keys().map(String::as_str)
    }

    /// The computed paths held (read, failed or being read), as written in the program.
    pub fn computed_paths(&self) -> Vec<String> {
        self.pictures.keys().filter(|path| !self.fixed.contains_key(*path)).cloned().collect()
    }

    /// The pictures of the computed paths that are read or failed, to hand on to the next generation (M7-12): a picture
    /// that is being read is not, the next generation reads it again.
    pub fn carried(&self) -> Vec<(String, State)> {
        self.pictures
            .iter()
            .filter(|(path, state)| !self.fixed.contains_key(*path) && **state != State::Loading)
            .map(|(path, state)| (path.clone(), state.clone()))
            .collect()
    }

    /// Takes the pictures of the previous generation for the computed paths, so that a picture that is still shown is
    /// shown at once, without a read (M7-12). Called before the first read.
    pub fn carry(&mut self, pictures: Vec<(String, State)>) {
        for (path, state) in pictures {
            if !self.fixed.contains_key(&path) {
                self.pictures.entry(path).or_insert(state);
            }
        }
    }

    /// The device's texture size is known: a computed picture that is larger fails, as the ones that are read from now
    /// on do when they are taken (M7-12). Returns the pictures that fail now, in the order of their paths, each once. A
    /// fixed picture is not checked: it has always drawn nothing when it is too large.
    pub fn set_texture_limit(&mut self, limit: u32) -> Vec<Loaded> {
        self.texture_limit = Some(limit);
        let mut paths: Vec<String> =
            self.pictures.keys().filter(|path| !self.fixed.contains_key(*path)).cloned().collect();
        paths.sort();
        let mut failed = Vec::new();
        for path in paths {
            let Some(State::Ready(source)) = self.pictures.get(&path) else {
                continue;
            };
            if let Some(reason) = over_limit(source, limit) {
                self.pictures.insert(path.clone(), State::Failed(reason.clone()));
                failed.push(Loaded { path, failed: Some(reason) });
            }
        }
        failed
    }

    /// How many pictures are held: fixed ones and read ones, whatever their state.
    pub fn held(&self) -> usize {
        self.pictures.len()
    }

    /// How many of the held pictures are read ones (not fixed ones).
    pub fn computed_held(&self) -> usize {
        self.pictures.keys().filter(|path| !self.fixed.contains_key(*path)).count()
    }

    /// Frees the pictures whose path `keep` refuses, and drops the queued reads of those paths; a read in flight goes
    /// on, and its result is ignored. A fixed picture that is freed is ready again when it is asked for (its pixels
    /// stay in the program), a computed one is read again.
    pub fn release(&mut self, keep: impl Fn(&str) -> bool) {
        self.pictures.retain(|path, _| keep(path));
        self.worker.retain(|job| keep(&job.path));
        self.asked.retain(|path| keep(path));
    }

    /// Whether a picture is being read.
    pub fn loading(&self) -> bool {
        self.pictures.values().any(|state| *state == State::Loading)
    }

    /// Waits until the worker has a result for the program, if a picture is being read (`take_loaded` takes it).
    pub fn wait_loading(&mut self) {
        if self.loading() {
            self.worker.wait_result();
        }
    }
}

/// The reason a picture cannot be drawn when it is larger than the texture size `limit` of the device; None for one
/// that fits, and for an SVG, which is rastered at the size it is shown (its raster is checked when it is drawn).
fn over_limit(source: &Source, limit: u32) -> Option<String> {
    match source {
        Source::Raster(picture) if picture.width > limit || picture.height > limit => Some(format!(
            "the picture is {} x {} pixels, larger than the device's texture size",
            picture.width, picture.height
        )),
        _ => None,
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
        let picture = decode_png(&bytes).expect("a valid picture");
        assert_eq!((picture.width, picture.height), (2, 1));
        assert_eq!(picture.pixels, vec![128, 0, 0, 128, 0, 0, 255, 255]);
    }

    #[test]
    fn rgb8_is_opaque() {
        let bytes = plain(1, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[10, 20, 30]);
        assert_eq!(decode_png(&bytes).expect("a valid picture").pixels, vec![10, 20, 30, 255]);
    }

    #[test]
    fn gray_and_gray_alpha_are_expanded_to_all_channels() {
        let gray = plain(2, 1, png::ColorType::Grayscale, png::BitDepth::Eight, &[100, 200]);
        assert_eq!(decode_png(&gray).expect("a valid picture").pixels, vec![100, 100, 100, 255, 200, 200, 200, 255]);
        let gray_alpha = plain(1, 1, png::ColorType::GrayscaleAlpha, png::BitDepth::Eight, &[200, 51]);
        // 200 at a fifth of the opacity: 200 * 51 / 255 = 40.
        assert_eq!(decode_png(&gray_alpha).expect("a valid picture").pixels, vec![40, 40, 40, 51]);
    }

    #[test]
    fn low_bit_depth_gray_is_scaled_to_eight_bits() {
        // Four 1-bit pixels, 1 0 1 1, and four 2-bit pixels 0 1 2 3 (packed one row each).
        let one_bit = plain(4, 1, png::ColorType::Grayscale, png::BitDepth::One, &[0b1011_0000]);
        let pixels = decode_png(&one_bit).expect("a valid picture").pixels;
        assert_eq!(pixels.chunks(4).map(|p| p[0]).collect::<Vec<_>>(), vec![255, 0, 255, 255]);
        let two_bit = plain(4, 1, png::ColorType::Grayscale, png::BitDepth::Two, &[0b00_01_10_11]);
        let pixels = decode_png(&two_bit).expect("a valid picture").pixels;
        assert_eq!(pixels.chunks(4).map(|p| p[0]).collect::<Vec<_>>(), vec![0, 85, 170, 255]);
    }

    #[test]
    fn sixteen_bit_channels_keep_their_high_byte() {
        let bytes =
            plain(1, 1, png::ColorType::Rgba, png::BitDepth::Sixteen, &[0x80, 0x01, 0xff, 0xff, 0, 0, 0xff, 0xff]);
        assert_eq!(decode_png(&bytes).expect("a valid picture").pixels, vec![0x80, 0xff, 0, 255]);
    }

    #[test]
    fn palette_is_expanded_and_its_transparent_entry_is_alpha_zero() {
        // Index 0 is opaque red, index 1 is green and transparent (tRNS).
        let bytes = encode(2, 1, png::ColorType::Indexed, png::BitDepth::Eight, &[0, 1], |e| {
            e.set_palette(vec![255, 0, 0, 0, 255, 0]);
            e.set_trns(vec![255, 0]);
        });
        assert_eq!(decode_png(&bytes).expect("a valid picture").pixels, vec![255, 0, 0, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn rgb_colour_key_is_transparent() {
        // The colour key (tRNS) is pure green: that pixel is alpha 0, the others stay opaque.
        let bytes = encode(2, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[0, 255, 0, 9, 9, 9], |e| {
            // The key as 16 bit values per channel, R G B: pure green.
            e.set_trns(vec![0, 0, 0, 255, 0, 0]);
        });
        let pixels = decode_png(&bytes).expect("a valid picture").pixels;
        assert_eq!(pixels, vec![0, 0, 0, 0, 9, 9, 9, 255]);
    }

    #[test]
    fn a_file_that_is_not_png_is_refused() {
        assert_eq!(decode(b"GIF89a....").unwrap_err(), UNKNOWN_FORMAT);
        assert_eq!(decode(&[]).unwrap_err(), UNKNOWN_FORMAT);
    }

    #[test]
    fn a_cut_short_png_is_broken_with_its_reason() {
        let bytes = plain(4, 4, png::ColorType::Rgba, png::BitDepth::Eight, &[7; 64]);
        let error = decode_png(&bytes[..bytes.len() / 2]).unwrap_err();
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
        let picture =
            decode_png(&plain(1, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[1, 2, 3])).expect("a picture");
        let fixed = BTreeMap::from([("start.png".to_string(), Source::Raster(Arc::new(picture.clone())))]);
        // The root does not exist: only the checker's picture can be ready.
        let mut images = Images::new(PathBuf::from("/nonexistent-kachel-root"), &fixed);
        match images.get("start.png") {
            State::Ready(Source::Raster(p)) => assert_eq!(*p, picture),
            State::Ready(Source::Vector(_)) => panic!("the fixed picture is a PNG"),
            State::Loading => panic!("the fixed picture is loading"),
            State::Failed(reason) => panic!("the fixed picture failed: {reason}"),
        }
    }

    /// M7-12: the pictures of the previous generation are shown at once, with no read, and a picture that was being
    /// read is not carried (the next generation reads it again).
    #[test]
    fn a_carried_picture_is_ready_at_once_and_a_loading_one_is_not() {
        let picture = Picture { width: 1, height: 1, pixels: vec![1, 2, 3, 4], hash: 7, mips: Vec::new() };
        let mut images = Images::new(PathBuf::from("/nonexistent-kachel-root"), &BTreeMap::new());
        images.carry(vec![("shown.png".to_string(), State::Ready(Source::Raster(Arc::new(picture.clone()))))]);
        match images.get("shown.png") {
            State::Ready(Source::Raster(p)) => assert_eq!(*p, picture),
            other => panic!("the carried picture is ready at once, got {other:?}"),
        }
        assert!(!images.loading(), "a carried picture is not read again");

        let _ = images.get("reading.png");
        assert_eq!(images.carried().len(), 1, "only the picture that is not loading is carried");
        assert_eq!(images.carried()[0].0, "shown.png");
    }

    /// The state of a computed path once its read is over: asks for it, and takes the results of the worker until the
    /// path is no longer loading (ten seconds at most).
    fn settled(images: &mut Images, path: &str) -> State {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            images.take_loaded();
            match images.get(path) {
                State::Loading if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(1))
                }
                state => return state,
            }
        }
    }

    /// A computed path is loading when it is asked for first, and ready once its result is taken.
    #[test]
    fn a_computed_path_is_loading_until_its_result_is_taken() {
        let dir = Dir::new("loading");
        std::fs::write(dir.0.join("made.png"), plain(1, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[9, 8, 7]))
            .expect("the file");
        let mut images = Images::new(dir.0.clone(), &BTreeMap::new());
        assert_eq!(images.get("made.png"), State::Loading, "the read is asked for, not done");
        assert!(images.loading());
        let mut loaded = Vec::new();
        while loaded.is_empty() {
            loaded = images.take_loaded();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(loaded, [Loaded { path: "made.png".into(), failed: None }]);
        assert!(!images.loading());
        assert!(matches!(images.get("made.png"), State::Ready(Source::Raster(_))));
    }

    /// A read that fails is taken with its reason, and a picture that is kept is not taken again.
    #[test]
    fn a_failed_read_is_taken_with_its_reason_once() {
        let dir = Dir::new("failed-taken");
        let mut images = Images::new(dir.0.clone(), &BTreeMap::new());
        assert_eq!(images.get("gone.png"), State::Loading);
        let mut loaded = Vec::new();
        while loaded.is_empty() {
            loaded = images.take_loaded();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(loaded, [Loaded { path: "gone.png".into(), failed: Some("the file is missing".into()) }]);
        assert!(images.take_loaded().is_empty(), "the result is taken once");
        assert_eq!(images.get("gone.png"), State::Failed("the file is missing".into()), "the failure is kept");
    }

    /// A picture that no program path asks for any more is freed: its state is gone, and a queued read of it is
    /// dropped. A fixed picture is ready again at once when it is asked for, as the program keeps its pixels.
    #[test]
    fn a_picture_that_is_no_longer_kept_is_freed_and_a_fixed_one_is_ready_again() {
        let dir = Dir::new("release");
        std::fs::write(dir.0.join("made.png"), plain(1, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[9, 8, 7]))
            .expect("the file");
        let fixed_picture =
            decode_png(&plain(1, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[1, 2, 3])).expect("a picture");
        let fixed = BTreeMap::from([("ok.png".to_string(), Source::Raster(Arc::new(fixed_picture)))]);
        let mut images = Images::new(dir.0.clone(), &fixed);
        assert!(matches!(settled(&mut images, "made.png"), State::Ready(_)));
        assert!(matches!(images.get("ok.png"), State::Ready(_)));
        assert_eq!(images.held(), 2);
        images.release(|_| false);
        assert_eq!(images.held(), 0, "neither picture is held any more");
        assert!(matches!(images.get("ok.png"), State::Ready(_)), "a fixed picture is ready again at once");
        assert_eq!(images.held(), 1);
    }

    /// A read that is queued and no longer wanted is not made at all: the read in flight goes on, and its result is
    /// the only one taken.
    #[test]
    fn a_queued_read_that_is_no_longer_wanted_is_not_made() {
        let dir = Dir::new("release-queued");
        let gate = dir.0.join("gate.png");
        let status = std::process::Command::new("mkfifo").arg(&gate).status().expect("mkfifo runs");
        assert!(status.success());
        std::fs::write(dir.0.join("later.png"), plain(1, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[1, 1, 1]))
            .expect("the file");
        let mut images = Images::new(dir.0.clone(), &BTreeMap::new());
        assert_eq!(images.get("gate.png"), State::Loading);
        assert_eq!(images.get("later.png"), State::Loading);
        images.release(|path| path == "gate.png");
        drop(std::fs::OpenOptions::new().write(true).open(&gate).expect("the gate opens for writing"));
        let mut loaded = Vec::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while loaded.is_empty() && std::time::Instant::now() < deadline {
            loaded.extend(images.take_loaded());
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(loaded.iter().map(|l| l.path.as_str()).collect::<Vec<_>>(), ["gate.png"]);
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(images.take_loaded().is_empty(), "later.png was dropped from the queue, not read");
        assert_eq!(images.held(), 1, "only the gate is held");
    }

    /// A computed picture comes from the worker with its mip levels made there: they are the ones `mip_levels` gives.
    #[test]
    fn a_computed_picture_comes_with_its_mip_levels_made_on_the_worker() {
        let dir = Dir::new("mips");
        std::fs::write(dir.0.join("made.png"), plain(4, 4, png::ColorType::Rgb, png::BitDepth::Eight, &[7; 48]))
            .expect("the file");
        let mut images = Images::new(dir.0.clone(), &BTreeMap::new());
        let State::Ready(Source::Raster(picture)) = settled(&mut images, "made.png") else {
            panic!("the picture is ready")
        };
        // The levels below the picture only: the picture itself is not held twice (a 4K wallpaper has 33 MB of it).
        assert_eq!(picture.mips.len(), 2, "the levels of 2 x 2 and 1 x 1");
        assert_eq!(picture.mips, mip_levels(picture.width, picture.height, &picture.pixels)[1..]);
    }

    /// A picture is equal to another of the same size and hash: its pixels and its levels are not compared (M7-12).
    #[test]
    fn a_picture_is_equal_by_its_size_and_hash_only() {
        let made = Picture { width: 2, height: 1, pixels: vec![1; 8], hash: 5, mips: Vec::new() };
        let same_hash = Picture { width: 2, height: 1, pixels: vec![9; 8], hash: 5, mips: vec![(1, 1, vec![0; 4])] };
        let other_hash = Picture { width: 2, height: 1, pixels: vec![1; 8], hash: 6, mips: Vec::new() };
        assert_eq!(made, same_hash, "the same size and hash are the same picture");
        assert_ne!(made, other_hash);
    }

    /// The reason of a picture that is over the texture size of the device.
    fn over_the_limit(width: u32, height: u32) -> String {
        format!("the picture is {width} x {height} pixels, larger than the device's texture size")
    }

    /// A computed picture that is ready when the device's texture size becomes known fails then, once: the failure is
    /// reported by `set_texture_limit`, and the state is failed from then on.
    #[test]
    fn a_computed_picture_over_the_texture_limit_fails_once_the_limit_is_known() {
        let dir = Dir::new("limit");
        std::fs::write(dir.0.join("wide.png"), plain(2, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[1; 6]))
            .expect("the file");
        let mut images = Images::new(dir.0.clone(), &BTreeMap::new());
        assert!(matches!(settled(&mut images, "wide.png"), State::Ready(_)), "ready before the limit is known");
        let failed = images.set_texture_limit(1);
        assert_eq!(failed, [Loaded { path: "wide.png".into(), failed: Some(over_the_limit(2, 1)) }]);
        assert_eq!(images.get("wide.png"), State::Failed(over_the_limit(2, 1)));
        assert!(images.set_texture_limit(1).is_empty(), "a failure is reported once");
    }

    /// A read that is taken after the limit is known fails then, and a fixed picture is not checked against the limit.
    #[test]
    fn a_read_over_the_limit_fails_when_taken_and_a_fixed_picture_stays_ready() {
        let dir = Dir::new("limit-read");
        std::fs::write(dir.0.join("wide.png"), plain(2, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[1; 6]))
            .expect("the file");
        let fixed_picture =
            decode_png(&plain(2, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[1; 6])).expect("a picture");
        let fixed = BTreeMap::from([("fixed.png".to_string(), Source::Raster(Arc::new(fixed_picture)))]);
        let mut images = Images::new(dir.0.clone(), &fixed);
        images.set_texture_limit(1);
        assert_eq!(settled(&mut images, "wide.png"), State::Failed(over_the_limit(2, 1)));
        assert!(matches!(images.get("fixed.png"), State::Ready(_)), "a fixed picture is not checked");
    }

    #[test]
    fn a_computed_path_is_read_from_the_root_once_and_kept() {
        let dir = Dir::new("computed");
        let bytes = plain(1, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[9, 8, 7]);
        std::fs::write(dir.0.join("made.png"), &bytes).expect("the file");
        let mut images = Images::new(dir.0.clone(), &BTreeMap::new());
        let State::Ready(Source::Raster(first)) = settled(&mut images, "made.png") else { panic!("the file is ready") };
        // Removing the file does not matter: the picture is kept.
        std::fs::remove_file(dir.0.join("made.png")).expect("removed");
        let State::Ready(Source::Raster(second)) = images.get("made.png") else { panic!("the picture is kept") };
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
        assert!(matches!(settled(&mut images, path), State::Ready(_)));
    }

    #[test]
    fn a_missing_or_broken_computed_path_fails_with_its_reason() {
        let dir = Dir::new("failed");
        std::fs::write(dir.0.join("text.png"), b"text").expect("the file");
        let mut images = Images::new(dir.0.clone(), &BTreeMap::new());
        assert!(matches!(settled(&mut images, "gone.png"), State::Failed(r) if r == "the file is missing"));
        assert!(matches!(settled(&mut images, "text.png"), State::Failed(r) if r == UNKNOWN_FORMAT));
    }

    #[test]
    fn equal_pixels_have_equal_hashes_and_other_pixels_do_not() {
        let a = decode_png(&plain(1, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[1, 2, 3])).expect("a");
        let b = decode_png(&plain(1, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[1, 2, 3])).expect("b");
        let c = decode_png(&plain(1, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[1, 2, 4])).expect("c");
        assert_eq!(a.hash, b.hash);
        assert_ne!(a.hash, c.hash);
    }

    /// An SVG of a red square of 10 x 10 units, the whole picture.
    const SQUARE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="red"/></svg>"#;

    fn vector(bytes: &[u8]) -> Arc<Vector> {
        match decode(bytes) {
            Ok(Source::Vector(v)) => v,
            other => panic!("an SVG is a vector, got {other:?}"),
        }
    }

    /// A file over the 64 MiB limit is an error of the picture, and the read does not take more than the limit plus one
    /// byte. The file is sparse, so the test writes no data. A file at the limit is the next test.
    #[test]
    fn a_file_over_the_size_limit_fails_with_the_limit() {
        let dir = std::env::temp_dir().join(format!("kachel-image-limit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory");
        let big = std::fs::File::create(dir.join("big.png")).expect("a file");
        big.set_len(MAX_FILE_BYTES + 1).expect("a sparse file");
        let reason = read(&dir, "big.png").expect_err("a file over the limit fails");
        assert_eq!(reason, "the file is larger than 64 MiB");
        std::fs::remove_dir_all(&dir).expect("the directory is removed");
    }

    /// A file of exactly the limit is read, not refused for its size: zeros are no image, so its reason is the decoder's,
    /// and it is not the size reason.
    #[test]
    fn a_file_exactly_at_the_size_limit_is_read_and_fails_as_a_picture_not_as_too_large() {
        let dir = std::env::temp_dir().join(format!("kachel-image-at-limit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory");
        let at = std::fs::File::create(dir.join("at.png")).expect("a file");
        at.set_len(MAX_FILE_BYTES).expect("a sparse file");
        let reason = read(&dir, "at.png").expect_err("zeros are not an image");
        std::fs::remove_dir_all(&dir).expect("the directory is removed");
        assert_ne!(reason, "the file is larger than 64 MiB", "a file at the limit is not too large");
        assert!(!reason.contains("larger"), "the reason is the decoder's: {reason}");
    }

    /// A computed path that is freed while its read is asked for is not waited for any more: its entry in `asked` goes
    /// with the job (the paths of dropped jobs stayed in it).
    #[test]
    fn a_freed_path_is_no_longer_waited_for() {
        let mut images = Images::new(PathBuf::from("/nonexistent"), &BTreeMap::new());
        assert_eq!(images.get("gone.png"), State::Loading);
        images.release(|_| false);
        assert!(!images.asked.contains("gone.png"), "the freed path is not waited for");
    }

    /// The natural size of an SVG is its `width` and `height`.
    #[test]
    fn svg_natural_size_is_its_width_and_height() {
        let bytes = br#"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="20"><rect width="30" height="20" fill="red"/></svg>"#;
        assert_eq!((vector(bytes).width, vector(bytes).height), (30.0, 20.0));
    }

    /// Without `width` and `height` the natural size is the view box.
    #[test]
    fn svg_without_a_size_takes_its_view_box() {
        let bytes = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 10"><rect width="40" height="10" fill="red"/></svg>"#;
        let v = vector(bytes);
        assert_eq!((v.width, v.height), (40.0, 10.0));
    }

    /// The format is the content: a PNG is a raster and an SVG a vector, whatever the bytes before them are.
    #[test]
    fn the_format_is_found_from_the_content() {
        let png = plain(1, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[1, 2, 3]);
        assert!(matches!(decode(&png), Ok(Source::Raster(_))));
        assert!(matches!(
            decode(b"  \n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"2\" height=\"2\"/>"),
            Ok(Source::Vector(_))
        ));
    }

    /// A broken SVG is broken with its reason, as a broken PNG is.
    #[test]
    fn a_broken_svg_is_broken_with_its_reason() {
        let error = decode(b"<svg width=\"10\" height=\"10\"><rect").unwrap_err();
        assert!(error.starts_with("broken SVG image: "), "{error}");
    }

    /// Text that is neither a PNG nor an SVG is named as such.
    #[test]
    fn a_text_file_is_neither_a_png_nor_an_svg() {
        assert_eq!(decode(b"not a PNG image, just text").unwrap_err(), UNKNOWN_FORMAT);
    }

    /// The raster has the size asked for: the square stretched to 4 x 2 is red and opaque everywhere.
    #[test]
    fn a_raster_of_an_svg_has_the_requested_size() {
        let picture = vector(SQUARE).raster(4, 2).expect("a picture");
        assert_eq!((picture.width, picture.height), (4, 2));
        assert_eq!(picture.pixels, [255, 0, 0, 255].repeat(8));
    }

    /// The pixels are premultiplied RGBA8 and keep their transparency: half of a 2 x 1 picture is red, half is clear.
    #[test]
    fn a_raster_of_an_svg_is_premultiplied_and_keeps_transparency() {
        let bytes = br#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="1"><rect width="1" height="1" fill="red"/></svg>"#;
        assert_eq!(vector(bytes).raster(2, 1).expect("a picture").pixels, [255, 0, 0, 255, 0, 0, 0, 0]);
    }

    /// An `<image>` of an SVG reads no file: a PNG on the disk, named by its absolute path, is not drawn.
    #[test]
    fn an_svg_reads_no_image_file() {
        let dir = Dir::new("svg-image");
        let file = dir.0.join("red.png");
        std::fs::write(&file, plain(1, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[255, 0, 0])).expect("the file");
        let bytes = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="1" height="1"><image width="1" height="1" xlink:href="{}"/></svg>"#,
            file.display()
        );
        assert_eq!(vector(bytes.as_bytes()).raster(1, 1).expect("a picture").pixels, [0, 0, 0, 0]);
    }

    /// `<text>` draws nothing: there is no font in an SVG (the text feature is off).
    #[test]
    fn svg_text_draws_nothing() {
        let bytes = br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><text x="0" y="8" font-size="8" fill="red">Hi</text></svg>"#;
        assert!(vector(bytes).raster(20, 10).expect("a picture").pixels.chunks(4).all(|p| p[3] == 0));
    }

    /// A computed path that is an SVG is read like a PNG, and a broken one fails with its reason.
    #[test]
    fn a_computed_svg_path_is_read_and_a_broken_one_fails() {
        let dir = Dir::new("svg-computed");
        std::fs::write(dir.0.join("icon.svg"), SQUARE).expect("the file");
        std::fs::write(dir.0.join("bad.svg"), b"<svg width=\"1\"").expect("the file");
        let mut images = Images::new(dir.0.clone(), &BTreeMap::new());
        assert!(matches!(settled(&mut images, "icon.svg"), State::Ready(Source::Vector(_))));
        assert!(matches!(settled(&mut images, "bad.svg"), State::Failed(r) if r.starts_with("broken SVG image: ")));
    }
}
