//! Decodes the files of `Image` paints: the pixels of a PNG, JPEG or WebP, or an SVG with its natural size (M7, ADR 0079,
//! ADR 0091). The format is found from the content, not the name.

use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;

mod formats;
pub mod pixels;
mod rasterizer;
mod worker;
pub use rasterizer::{RasterTask, Rastered};
pub use worker::{Done, ReadPath, Task, Worker};

mod need;
pub use need::Need;

mod places;
pub use places::Places;

use resvg::{tiny_skia, usvg};

/// A decoded picture: its size in pixels and its pixels as premultiplied RGBA8, row by row from the top left.
/// `hash` identifies the pixels, so that a renderer can keep a texture per picture.
#[derive(Debug, Clone)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// The size of the picture in its file. It is larger than `width` x `height` when the picture is kept smaller because it
    /// is shown small (`Need`, ADR 0091); `fit` and `slice` count in these pixels.
    pub full: (u32, u32),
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

/// The width and the height that the header of a PNG or a JPEG file says, read before any pixel is made. None for any
/// other file, or a header that cannot be read (then `decode` judges the file). A caller that must refuse a size does
/// it with this, not with a decoded picture (ADR 0104: a small file can ask for a huge picture).
pub fn header_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.starts_with(PNG_SIGNATURE) {
        let (width, height) = pixels::png_header_size(bytes)?;
        return Some((u32::try_from(width).ok()?, u32::try_from(height).ok()?));
    }
    if formats::is_jpeg(bytes) {
        return formats::jpeg_header_size(bytes);
    }
    None
}

/// Decodes a file from its content: a PNG, a JPEG, a WebP, or an SVG when the text starts with `<` (after white space and
/// a byte order mark). Anything else is `UNKNOWN_FORMAT`. The name of the file is not looked at.
pub fn decode(bytes: &[u8]) -> Result<Source, String> {
    let mut source = decode_unhashed(bytes)?;
    if let Source::Raster(picture) = &mut source {
        if let Some(made) = Arc::get_mut(picture) {
            made.hash = pixel_hash(made);
        }
    }
    Ok(source)
}

/// `decode`, with the hash of a raster still to be made.
fn decode_unhashed(bytes: &[u8]) -> Result<Source, String> {
    if bytes.starts_with(PNG_SIGNATURE) {
        return decode_png_unhashed(bytes).map(|p| Source::Raster(Arc::new(p)));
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
    let mut picture = decode_png_unhashed(bytes)?;
    picture.hash = pixel_hash(&picture);
    Ok(picture)
}

fn decode_png_unhashed(bytes: &[u8]) -> Result<Picture, String> {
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
        png::ColorType::Rgba => {
            buf.as_chunks::<4>().0.iter().flat_map(|p| premultiply(p[0], p[1], p[2], p[3])).collect()
        }
        png::ColorType::Rgb => buf.as_chunks::<3>().0.iter().flat_map(|p| premultiply(p[0], p[1], p[2], 255)).collect(),
        png::ColorType::GrayscaleAlpha => {
            buf.as_chunks::<2>().0.iter().flat_map(|p| premultiply(p[0], p[0], p[0], p[1])).collect()
        }
        png::ColorType::Grayscale => buf.iter().flat_map(|&g| premultiply(g, g, g, 255)).collect(),
        png::ColorType::Indexed => return Err(broken("the palette was not expanded".to_string())),
    };
    Ok(unhashed(width, height, pixels))
}

/// A picture of these pixels, with the hash of its size and pixels.
fn picture(width: u32, height: u32, pixels: Vec<u8>) -> Picture {
    let mut picture = unhashed(width, height, pixels);
    picture.hash = pixel_hash(&picture);
    picture
}

/// A picture of these pixels whose hash is still to be made: a decoder gives one, since a large picture may be made smaller
/// first.
fn unhashed(width: u32, height: u32, pixels: Vec<u8>) -> Picture {
    Picture { width, height, full: (width, height), pixels, hash: 0, mips: Vec::new() }
}

fn pixel_hash(picture: &Picture) -> u64 {
    hash_of(&(picture.width, picture.height, &picture.pixels))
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
        let src: &[u8] = levels.last().map_or(pixels, |(_, _, src)| src);
        let level = halved(w, h, src);
        (w, h) = (level.0, level.1);
        levels.push(level);
    }
    levels
}

/// The next mip level of `src`, a picture of `w` x `h` pixels.
fn halved(w: u32, h: u32, src: &[u8]) -> (u32, u32, Vec<u8>) {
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
    (nw, nh, out)
}

pub(crate) fn hash_of<T: Hash + ?Sized>(value: &T) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// Reads and decodes the file at `path`: relative to `root`, the project root, or absolute (`Path::join` keeps an
/// absolute path as it is). The reason it cannot be used is the message: "the file is missing", the read error, or what
/// `decode` says.
pub fn read(root: &Path, path: &str) -> Result<Source, String> {
    decode(&read_bytes(&root.join(path))?)
}

/// The pixels (premultiplied RGBA) of a small copy of the picture in `file`, no side longer than `side`: enough to tell
/// its colors. The error is as for `read`.
pub fn read_small(file: &Path, side: u32) -> Result<Vec<u8>, String> {
    match decode_unhashed(&read_bytes(file)?)? {
        Source::Raster(picture) => {
            let picture = Arc::try_unwrap(picture).unwrap_or_else(|shared| (*shared).clone());
            let (mut w, mut h, mut pixels) = (picture.width, picture.height, picture.pixels);
            while w.max(h) > side {
                (w, h, pixels) = halved(w, h, &pixels);
            }
            Ok(pixels)
        }
        Source::Vector(vector) => {
            let scale = side as f32 / vector.width.max(vector.height);
            let at = |length: f32| ((length * scale).round() as u32).clamp(1, side);
            let small = vector.raster(at(vector.width), at(vector.height));
            small.map(|picture| picture.pixels).ok_or_else(|| "the SVG cannot be drawn".to_string())
        }
    }
}

/// `read` of `file` for a picture that is shown as `need` says, with its mip levels: one that is much too large is kept as the
/// smallest of its mip levels that is enough, so it is drawn as the whole picture would be.
pub(crate) fn read_for(file: &Path, need: Need) -> Result<Source, String> {
    let mut source = decode_unhashed(&read_bytes(file)?)?;
    // The picture was just decoded, so nothing else holds it.
    if let Source::Raster(picture) = &mut source {
        if let Some(made) = Arc::get_mut(picture) {
            loop {
                let next = ((made.width / 2).max(1), (made.height / 2).max(1));
                if next == (made.width, made.height) || !need.is_met(made.full, next) {
                    break;
                }
                (made.width, made.height, made.pixels) = halved(made.width, made.height, &made.pixels);
            }
            made.mips = mip_levels_below(made.width, made.height, &made.pixels);
            made.hash = pixel_hash(made);
        }
    }
    Ok(source)
}

fn read_bytes(file: &Path) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(file).map_err(|e| match e.kind() {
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
    Ok(bytes)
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

/// What a picture of an `Image` is held by: the path of a file as the program writes it, or the content key of the pixels
/// of a `Bytes` that `icons.pixels` made (M13, ADR 0106). A path is a string and a key a number, so no path is a key.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Key {
    Path(String),
    Pixels(u64),
}

/// The content key of a `Bytes` value: the number that `icons.pixels` stores in its value (`pixels::stored_key`), so no
/// pixels are hashed for it; any other `Bytes`, a foreign or a short one, is hashed whole. A picture of pixels is held
/// by its key. A forged value with a number that is held gives the held picture, whatever its bytes are; one whose
/// number is not held yet is refused by `decode`.
pub fn content_key(bytes: &[u8]) -> u64 {
    pixels::stored_key(bytes).unwrap_or_else(|| hash_of(bytes))
}

/// A picture that the worker read for a program (`Images::take_loaded`), or that became broken in a texture size that is
/// now known: its key, and the reason it failed, if it did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded {
    pub key: Key,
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

/// A read whose result the loader waits for.
struct Asked {
    /// The number of the read.
    number: u64,
    /// The file changed since the read was asked for: it is read again after the result (M7-12).
    again: bool,
}

/// The pictures of a running program, by the path as written in `Image(PATH)` (#175). The fixed paths are the pictures
/// the checker read and are ready at once. A computed path is read by the worker (#177): the first request gives `Loading`,
/// and the result is taken with `take_loaded`, which the program makes after the worker wakes its loop. In a shell the
/// read waits until a frame has said how large the picture is shown (`need`, ADR 0091).
pub struct Images {
    places: Places,
    /// The largest side of a texture the device has, once the render side knows it (`set_texture_limit`).
    texture_limit: Option<u32>,
    pictures: HashMap<String, State>,
    /// The fixed pictures, as the checker read them: a freed one is ready again from here.
    fixed: BTreeMap<String, Source>,
    /// The worker that reads the computed paths; it has no thread until the first read.
    worker: Worker<ReadPath>,
    /// The computed paths whose result the loader waits for. A path is read once at a time, also with several threads: what
    /// is asked meanwhile is read after the result. A result for a path that was freed since is dropped.
    asked: HashMap<String, Asked>,
    /// The number of the last read.
    reads: u64,
    /// The pictures of the values of `icons.pixels`, by content key (`content_key`). Each is ready or failed from the
    /// first call, as it is decoded then; a value that no element shows is freed by `release_pixels`.
    pixel_pictures: HashMap<u64, State>,
    /// The pictures of pixels that failed when they were made, not yet taken by `take_loaded` (so that they are said so once).
    pixel_failures: Vec<Loaded>,
    /// Whether a first read waits for `need`. Off, a picture is read whole when it is first asked for.
    by_need: bool,
    /// How large the computed pictures are shown, by path: the most that was said while the picture is held.
    needs: HashMap<String, Need>,
}

/// How many pictures are decoded at a time (ADR 0091), on a machine with enough cores. Each holds its whole pixels until it
/// is made smaller.
const DECODERS: usize = 4;

impl Images {
    /// The loader of the project at `root`, with the pictures the checker read for the fixed paths.
    pub fn new(root: PathBuf, fixed: &BTreeMap<String, Source>) -> Images {
        let pictures = fixed.iter().map(|(path, source)| (path.clone(), State::Ready(source.clone()))).collect();
        Images {
            places: Places::of(root),
            texture_limit: None,
            pictures,
            fixed: fixed.clone(),
            worker: Worker::with_threads(DECODERS.min(std::thread::available_parallelism().map_or(1, usize::from))),
            asked: HashMap::new(),
            reads: 0,
            pixel_pictures: HashMap::new(),
            pixel_failures: Vec::new(),
            by_need: false,
            needs: HashMap::new(),
        }
    }

    /// The places of a run, whose files may be fakes.
    pub fn set_places(&mut self, places: Places) {
        self.places = places;
    }

    /// From now on a computed picture is read when `need` says how large it is shown, not when it is first asked for.
    pub fn read_by_need(&mut self) {
        self.by_need = true;
    }

    /// A frame shows the computed picture at `path` as large as `need`. The first time it is read; later it is read again
    /// when the picture that is held is too small, and that one stays until the new one is ready.
    pub fn need(&mut self, path: &str, need: Need) {
        if self.fixed.contains_key(path) {
            return;
        }
        let Some(state) = self.pictures.get(path) else {
            return;
        };
        let most = self.needs.get(path).map_or(need, |known| known.most(need));
        let read = match state {
            State::Loading => true,
            State::Ready(Source::Raster(p)) => !most.is_met(p.full, (p.width, p.height)),
            State::Ready(Source::Vector(_)) | State::Failed(_) => false,
        };
        self.needs.insert(path.to_string(), most);
        // A read in flight may be for a smaller size: the frame that shows its picture says the need again.
        if read && !self.asked.contains_key(path) {
            self.request(path);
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
        if !self.by_need {
            self.request(path);
        }
        State::Loading
    }

    /// The picture of the pixels of a `Bytes` value with the content key `key` (`content_key`), made from `bytes`. It is
    /// decoded at once, on the calling thread, when the key is not held yet: the state is `Ready` or `Failed` from the
    /// first call, never `Loading`. A held key keeps its picture, whatever its bytes are, and `release_pixels` frees it.
    /// The mip levels are made here, once, and a picture over the texture size of the device fails.
    pub fn pixels(&mut self, key: u64, bytes: &[u8]) -> State {
        if let Some(state) = self.pixel_pictures.get(&key) {
            return state.clone();
        }
        let state = match pixels::decode(bytes) {
            Ok(mut picture) => {
                picture.mips = mip_levels_below(picture.width, picture.height, &picture.pixels);
                let source = Source::Raster(Arc::new(picture));
                match self.texture_limit.and_then(|limit| over_limit(&source, limit)) {
                    Some(reason) => State::Failed(reason),
                    None => State::Ready(source),
                }
            }
            Err(reason) => State::Failed(reason),
        };
        if let State::Failed(reason) = &state {
            self.pixel_failures.push(Loaded { key: Key::Pixels(key), failed: Some(reason.clone()) });
        }
        self.pixel_pictures.insert(key, state.clone());
        state
    }

    /// Frees the pictures of pixels whose key `keep` refuses (the ones that no element shows any more).
    pub fn release_pixels(&mut self, keep: impl Fn(u64) -> bool) {
        self.pixel_pictures.retain(|key, _| keep(*key));
    }

    /// Whether the picture held by `key` can be shown, or why not, as `outcome` says for a path. None while a path is
    /// not known yet, and for a pixel picture that is not made yet.
    pub fn outcome_of(&self, key: &Key) -> Option<Result<(), String>> {
        match key {
            Key::Path(path) => self.outcome(path),
            Key::Pixels(number) => match self.pixel_pictures.get(number) {
                Some(State::Failed(reason)) => Some(Err(reason.clone())),
                Some(_) => Some(Ok(())),
                None => None,
            },
        }
    }

    /// Whether the picture at `path` can be shown, or why not. None while it is not known yet; nothing is asked for.
    pub fn outcome(&self, path: &str) -> Option<Result<(), String>> {
        match self.pictures.get(path) {
            Some(State::Ready(_)) => Some(Ok(())),
            Some(State::Failed(reason)) => Some(Err(reason.clone())),
            Some(State::Loading) => None,
            None => self.fixed.contains_key(path).then_some(Ok(())),
        }
    }

    /// Asks the worker for the file of `path`, and waits for its result.
    fn request(&mut self, path: &str) {
        self.reads += 1;
        self.asked.insert(path.to_string(), Asked { number: self.reads, again: false });
        let need = self.needs.get(path).copied().unwrap_or(Need::WHOLE);
        self.worker.request(ReadPath {
            file: self.places.file(path),
            path: path.to_string(),
            need,
            number: self.reads,
        });
    }

    /// Reads the file of the computed `path` again, as its file changed (M7-12). A picture that is shown stays shown
    /// until the new one is there: its state is not `Loading` in between. A fixed or unknown path is not read.
    pub fn reread(&mut self, path: &str) {
        if self.fixed.contains_key(path) || !self.pictures.contains_key(path) {
            return;
        }
        if let Some(asked) = self.asked.get_mut(path) {
            asked.again = true;
        } else if self.pictures[path] != State::Loading {
            // One that is loading and not asked for waits for `need`, and is read then.
            self.request(path);
        }
    }

    /// Takes the results of the worker: the pictures that were read are ready or failed now, and a read again replaces
    /// the picture it was read for. Returns them in the order the results came, with the reason of a failure.
    pub fn take_loaded(&mut self) -> Vec<Loaded> {
        let mut loaded = std::mem::take(&mut self.pixel_failures);
        for done in self.worker.take_done() {
            if self.asked.get(&done.path).is_none_or(|asked| asked.number != done.number) {
                continue;
            }
            if self.asked.remove(&done.path).is_some_and(|asked| asked.again) {
                self.request(&done.path);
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
            loaded.push(Loaded { key: Key::Path(done.path), failed });
        }
        loaded
    }

    /// The file of the computed picture at `path`.
    pub fn file(&self, path: &str) -> PathBuf {
        self.places.file(path)
    }

    /// The root of the project.
    pub fn root(&self) -> &Path {
        &self.places.root
    }

    /// The fixed paths, as written in the program.
    pub fn fixed_paths(&self) -> impl Iterator<Item = &str> {
        self.fixed.keys().map(String::as_str)
    }

    /// The computed paths held (read, failed or being read), as written in the program.
    pub fn computed_paths(&self) -> Vec<String> {
        self.pictures.keys().filter(|path| !self.fixed.contains_key(*path)).cloned().collect()
    }

    /// The pictures of the computed paths that are read or failed, and those of pixels, to hand on to the next generation
    /// (M7-12): a picture that is being read is not, the next generation reads it again.
    pub fn carried(&self) -> Vec<(Key, State)> {
        let paths = self
            .pictures
            .iter()
            .filter(|(path, state)| !self.fixed.contains_key(*path) && **state != State::Loading)
            .map(|(path, state)| (Key::Path(path.clone()), state.clone()));
        let pixels = self.pixel_pictures.iter().map(|(number, state)| (Key::Pixels(*number), state.clone()));
        paths.chain(pixels).collect()
    }

    /// Takes the pictures of the previous generation, so that a picture that is still shown is shown at once, without a
    /// read or a decode (M7-12). Called before the first read.
    pub fn carry(&mut self, pictures: Vec<(Key, State)>) {
        for (key, state) in pictures {
            match key {
                Key::Path(path) if !self.fixed.contains_key(&path) => {
                    self.pictures.entry(path).or_insert(state);
                }
                Key::Path(_) => {}
                Key::Pixels(number) => {
                    self.pixel_pictures.entry(number).or_insert(state);
                }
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
                failed.push(Loaded { key: Key::Path(path), failed: Some(reason) });
            }
        }
        let mut numbers: Vec<u64> = self.pixel_pictures.keys().copied().collect();
        numbers.sort();
        for number in numbers {
            let Some(State::Ready(source)) = self.pixel_pictures.get(&number) else {
                continue;
            };
            if let Some(reason) = over_limit(source, limit) {
                self.pixel_pictures.insert(number, State::Failed(reason.clone()));
                failed.push(Loaded { key: Key::Pixels(number), failed: Some(reason) });
            }
        }
        failed
    }

    /// How many pictures are held: fixed ones, read ones and those of pixels, whatever their state.
    pub fn held(&self) -> usize {
        self.pictures.len() + self.pixel_pictures.len()
    }

    /// How many pictures of pixels are held.
    pub fn pixels_held(&self) -> usize {
        self.pixel_pictures.len()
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
        self.asked.retain(|path, _| keep(path));
        self.needs.retain(|path, _| keep(path));
    }

    /// Whether a picture is being read. One that waits for `need` is not: no frame shows it yet.
    pub fn loading(&self) -> bool {
        !self.asked.is_empty()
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
pub(crate) fn premultiply(r: u8, g: u8, b: u8, a: u8) -> [u8; 4] {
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
        let picture =
            Picture { width: 1, height: 1, full: (1, 1), pixels: vec![1, 2, 3, 4], hash: 7, mips: Vec::new() };
        let mut images = Images::new(PathBuf::from("/nonexistent-kachel-root"), &BTreeMap::new());
        images
            .carry(vec![(Key::Path("shown.png".to_string()), State::Ready(Source::Raster(Arc::new(picture.clone()))))]);
        match images.get("shown.png") {
            State::Ready(Source::Raster(p)) => assert_eq!(*p, picture),
            other => panic!("the carried picture is ready at once, got {other:?}"),
        }
        assert!(!images.loading(), "a carried picture is not read again");

        let _ = images.get("reading.png");
        assert_eq!(images.carried().len(), 1, "only the picture that is not loading is carried");
        assert_eq!(images.carried()[0].0, Key::Path("shown.png".to_string()));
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
        assert_eq!(loaded, [Loaded { key: Key::Path("made.png".into()), failed: None }]);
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
        assert_eq!(loaded, [Loaded { key: Key::Path("gone.png".into()), failed: Some("the file is missing".into()) }]);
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
        assert_eq!(loaded.iter().map(|l| l.key.clone()).collect::<Vec<_>>(), [Key::Path("gate.png".into())]);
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
        let made = Picture { width: 2, height: 1, full: (2, 1), pixels: vec![1; 8], hash: 5, mips: Vec::new() };
        let same_hash =
            Picture { width: 2, height: 1, full: (2, 1), pixels: vec![9; 8], hash: 5, mips: vec![(1, 1, vec![0; 4])] };
        let other_hash = Picture { width: 2, height: 1, full: (2, 1), pixels: vec![1; 8], hash: 6, mips: Vec::new() };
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
        assert_eq!(failed, [Loaded { key: Key::Path("wide.png".into()), failed: Some(over_the_limit(2, 1)) }]);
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

    /// A file that changes while it is read is read again, and what the first read found is shown until then: a file that
    /// changes all the time must not stay `loading`. The first read is taken before the second can be made, which waits for a
    /// FIFO that nobody writes again.
    #[test]
    fn a_read_is_taken_although_the_file_changed_since() {
        let dir = Dir::new("changed");
        let fifo = dir.0.join("held.png");
        assert!(std::process::Command::new("mkfifo").arg(&fifo).status().expect("mkfifo runs").success());
        let mut images = Images::new(dir.0.clone(), &BTreeMap::new());
        assert_eq!(images.get("held.png"), State::Loading);
        let bytes = plain(1, 1, png::ColorType::Rgb, png::BitDepth::Eight, &[9, 8, 7]);
        std::fs::write(&fifo, &bytes).expect("the first read gets the file");
        images.worker.wait_result();
        images.reread("held.png");
        images.reread("held.png");
        assert_eq!(images.reads, 1, "a path is not read twice at a time: two readers would share the FIFO");
        assert_eq!(images.take_loaded(), [Loaded { key: Key::Path("held.png".to_string()), failed: None }]);
        assert!(matches!(images.get("held.png"), State::Ready(_)));
        assert!(images.loading(), "the second read is still waited for");
        assert_eq!(images.reads, 2, "both changes are one read");
        std::fs::write(&fifo, &bytes).expect("the second read gets the file");
    }

    /// A computed path that is freed while its read is asked for is not waited for any more: its entry in `asked` goes
    /// with the job (the paths of dropped jobs stayed in it).
    #[test]
    fn a_freed_path_is_no_longer_waited_for() {
        let mut images = Images::new(PathBuf::from("/nonexistent"), &BTreeMap::new());
        assert_eq!(images.get("gone.png"), State::Loading);
        images.release(|_| false);
        assert!(!images.asked.contains_key("gone.png"), "the freed path is not waited for");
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

    /// `read_small` halves a picture until no side is longer than the side asked for: 300 x 100 gives 75 x 25 (kachel/material).
    #[test]
    fn read_small_halves_a_large_picture_until_its_longest_side_fits() {
        let dir = Dir::new("read-small-large");
        let file = dir.0.join("wide.png");
        let pixels = [200u8, 100, 50].repeat(300 * 100);
        std::fs::write(&file, plain(300, 100, png::ColorType::Rgb, png::BitDepth::Eight, &pixels)).expect("a file");
        let small = read_small(&file, 128).expect("a picture");
        assert_eq!(small.len(), 75 * 25 * 4, "300 x 100 is halved twice, to 75 x 25 pixels");
    }

    /// `read_small` keeps a picture that is small already.
    #[test]
    fn read_small_keeps_a_small_picture_as_it_is() {
        let dir = Dir::new("read-small-small");
        let file = dir.0.join("small.png");
        let pixels = [9u8, 8, 7].repeat(16 * 16);
        std::fs::write(&file, plain(16, 16, png::ColorType::Rgb, png::BitDepth::Eight, &pixels)).expect("a file");
        assert_eq!(read_small(&file, 128).expect("a picture").len(), 16 * 16 * 4);
    }

    /// `read_small` draws an SVG so that its longest side is the side asked for: 200 x 100 becomes 64 x 32.
    #[test]
    fn read_small_draws_an_svg_with_its_longest_side_at_the_side() {
        let dir = Dir::new("read-small-svg");
        let file = dir.0.join("wide.svg");
        let bytes = br#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><rect width="200" height="100" fill="red"/></svg>"#;
        std::fs::write(&file, bytes).expect("a file");
        assert_eq!(read_small(&file, 64).expect("a picture").len(), 64 * 32 * 4);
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

    /// A picture of `width` x `height` pixels in RGB with a pattern of its own, so that its mip levels differ.
    fn patterned(width: u32, height: u32) -> Vec<u8> {
        (0..width * height)
            .flat_map(|i| {
                let (x, y) = (i % width, i / width);
                [(x * 7 + y * 3) as u8, (x ^ y) as u8, (x * y) as u8]
            })
            .collect()
    }

    /// The results of the worker, taken until one comes (ten seconds at most).
    fn next_loaded(images: &mut Images) -> Vec<Loaded> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let loaded = images.take_loaded();
            if !loaded.is_empty() || std::time::Instant::now() >= deadline {
                return loaded;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    fn raster_size(state: State) -> (u32, u32) {
        match state {
            State::Ready(Source::Raster(p)) => (p.width, p.height),
            other => panic!("a ready raster is expected, got {other:?}"),
        }
    }

    /// A computed picture is not read before a frame says how large it is shown (ADR 0091).
    #[test]
    fn nothing_is_read_before_a_need_is_said() {
        let dir = Dir::new("need-none");
        std::fs::write(dir.0.join("made.png"), plain(4, 4, png::ColorType::Rgb, png::BitDepth::Eight, &[7; 48]))
            .expect("the file");
        let mut images = Images::new(dir.0.clone(), &BTreeMap::new());
        images.read_by_need();
        assert_eq!(images.get("made.png"), State::Loading);
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(images.take_loaded().is_empty(), "no read is asked for before the need");
        assert!(!images.loading(), "a picture that waits for its need is not being read");
        images.need("made.png", Need { width: 4.0, height: 4.0 });
        assert!(images.loading(), "the need starts the read");
        assert_eq!(raster_size(settled(&mut images, "made.png")), (4, 4));
    }

    /// A larger need reads the picture again; the held one stays ready until the new one is taken.
    #[test]
    fn a_larger_need_reads_again_and_the_held_picture_stays_until_it_is_taken() {
        let dir = Dir::new("need-larger");
        std::fs::write(
            dir.0.join("big.png"),
            plain(1024, 1024, png::ColorType::Rgb, png::BitDepth::Eight, &patterned(1024, 1024)),
        )
        .expect("the file");
        let mut images = Images::new(dir.0.clone(), &BTreeMap::new());
        images.read_by_need();
        images.get("big.png");
        // A box of 60 x 30 counts as 256 x 256: the mip level of 256 x 256 covers it.
        images.need("big.png", Need { width: 60.0, height: 30.0 });
        assert_eq!(raster_size(settled(&mut images, "big.png")), (256, 256));
        // 600 x 300 is more than the level of 512 x 512 covers, so the whole picture is read.
        images.need("big.png", Need { width: 600.0, height: 300.0 });
        assert!(images.loading());
        assert_eq!(raster_size(images.get("big.png")), (256, 256), "the held picture stays until the new one is taken");
        assert_eq!(next_loaded(&mut images), [Loaded { key: Key::Path("big.png".into()), failed: None }]);
        assert_eq!(raster_size(images.get("big.png")), (1024, 1024));
    }

    /// A need that is smaller than the held picture's does not read again.
    #[test]
    fn a_smaller_need_does_not_read() {
        let dir = Dir::new("need-smaller");
        std::fs::write(
            dir.0.join("big.png"),
            plain(1024, 1024, png::ColorType::Rgb, png::BitDepth::Eight, &patterned(1024, 1024)),
        )
        .expect("the file");
        let mut images = Images::new(dir.0.clone(), &BTreeMap::new());
        images.read_by_need();
        images.get("big.png");
        images.need("big.png", Need { width: 60.0, height: 30.0 });
        assert_eq!(raster_size(settled(&mut images, "big.png")), (256, 256));
        images.need("big.png", Need { width: 20.0, height: 20.0 });
        assert!(!images.loading(), "the held picture is large enough for a smaller box");
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(images.take_loaded().is_empty());
        assert_eq!(raster_size(images.get("big.png")), (256, 256));
    }

    /// `reread` keeps the need of the path: the file that changed is read at the size it is shown.
    #[test]
    fn a_reread_keeps_the_need() {
        let dir = Dir::new("need-reread");
        let file = dir.0.join("big.png");
        std::fs::write(&file, plain(1024, 1024, png::ColorType::Rgb, png::BitDepth::Eight, &patterned(1024, 1024)))
            .expect("the file");
        let mut images = Images::new(dir.0.clone(), &BTreeMap::new());
        images.read_by_need();
        images.get("big.png");
        images.need("big.png", Need { width: 60.0, height: 30.0 });
        assert_eq!(raster_size(settled(&mut images, "big.png")), (256, 256));
        std::fs::write(&file, plain(1024, 1024, png::ColorType::Rgb, png::BitDepth::Eight, &[3; 1024 * 1024 * 3]))
            .expect("the file");
        images.reread("big.png");
        assert_eq!(raster_size(settled(&mut images, "big.png")), (256, 256));
    }

    /// A released path forgets its need, so a picture that is read again waits for a new one.
    #[test]
    fn a_released_path_forgets_its_need() {
        let dir = Dir::new("need-released");
        std::fs::write(
            dir.0.join("big.png"),
            plain(1024, 1024, png::ColorType::Rgb, png::BitDepth::Eight, &patterned(1024, 1024)),
        )
        .expect("the file");
        let mut images = Images::new(dir.0.clone(), &BTreeMap::new());
        images.read_by_need();
        images.get("big.png");
        images.need("big.png", Need { width: 60.0, height: 30.0 });
        settled(&mut images, "big.png");
        images.release(|_| false);
        assert!(images.needs.is_empty(), "the freed path has no need");
        assert_eq!(images.get("big.png"), State::Loading);
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(images.take_loaded().is_empty(), "the freed path waits for a need again");
    }

    /// A picture kept smaller is the mip level of the whole picture, pixel by pixel (the drawn pixels are the same).
    #[test]
    fn a_picture_kept_smaller_is_the_whole_pictures_mip_level() {
        let dir = Dir::new("need-levels");
        let pixels = patterned(1024, 1024);
        std::fs::write(dir.0.join("big.png"), plain(1024, 1024, png::ColorType::Rgb, png::BitDepth::Eight, &pixels))
            .expect("the file");
        let whole = decode_png(&std::fs::read(dir.0.join("big.png")).expect("the file")).expect("a picture");
        let levels = mip_levels(whole.width, whole.height, &whole.pixels);
        let mut images = Images::new(dir.0.clone(), &BTreeMap::new());
        images.read_by_need();
        images.get("big.png");
        images.need("big.png", Need { width: 60.0, height: 30.0 });
        let State::Ready(Source::Raster(kept)) = settled(&mut images, "big.png") else {
            panic!("the picture is ready")
        };
        let (width, height, expected) = &levels[2];
        assert_eq!((kept.width, kept.height), (*width, *height));
        assert!(kept.pixels == *expected, "the kept picture is the mip level of the whole picture");
        assert_eq!(kept.full, (1024, 1024));
        assert_eq!(kept.mips, mip_levels_below(kept.width, kept.height, &kept.pixels));
    }
}

#[cfg(test)]
mod pixel_tests {
    use super::*;

    /// The value of `icons.pixels` for a 2 x 1 picture of a red and a green pixel.
    fn two_pixels() -> Vec<u8> {
        pixels::pixels(&[255, 0, 0, 0, 255, 0], 2, 1, 6, pixels::Layout::Rgb, 16)
    }

    /// The picture of a state that is ready; another state is a failure of the test.
    fn ready(state: State) -> Picture {
        match state {
            State::Ready(Source::Raster(picture)) => (*picture).clone(),
            other => panic!("a ready picture, got {other:?}"),
        }
    }

    /// The loader for a test: a root that holds no file, so that only the pixels can be ready.
    fn images() -> Images {
        Images::new(PathBuf::from("/nonexistent-kachel-root"), &BTreeMap::new())
    }

    /// A value that `icons.pixels` made is ready at once, its mip levels made by the loader, and nothing is read.
    #[test]
    fn pixels_are_ready_at_once_with_their_mip_levels_and_nothing_is_read() {
        let mut images = images();
        let bytes = two_pixels();
        let picture = ready(images.pixels(content_key(&bytes), &bytes));
        assert_eq!((picture.width, picture.height, picture.full), (2, 1, (2, 1)));
        assert_eq!(picture.mips, mip_levels_below(2, 1, &picture.pixels));
        assert!(!images.loading(), "a value is not read by a worker");
        assert!(images.take_loaded().is_empty());
    }

    /// A key is held: a second call with the key gives the picture of the first, whatever its bytes are, so the value is
    /// not decoded again.
    #[test]
    fn a_held_key_gives_its_picture_without_a_decode() {
        let mut images = images();
        let bytes = two_pixels();
        let key = content_key(&bytes);
        let first = ready(images.pixels(key, &bytes));
        let other = pixels::pixels(&[9u8; 3], 1, 1, 3, pixels::Layout::Rgb, 16);
        assert_eq!(ready(images.pixels(key, &other)), first);
        assert_eq!(images.held(), 1);
    }

    /// A broken value is failed with its reason at once, and a value that `icons.pixels` did not make is failed with the
    /// reason that says so.
    #[test]
    fn broken_and_foreign_values_are_failed_at_once_with_their_reason() {
        let mut images = images();
        let broken = pixels::pixels(&[0u8; 13], 2, 2, 8, pixels::Layout::Rgb, 16);
        assert_eq!(
            images.pixels(content_key(&broken), &broken),
            State::Failed("the data has 13 bytes, 14 are needed".into())
        );
        let foreign = b"hello".to_vec();
        match images.pixels(content_key(&foreign), &foreign) {
            State::Failed(reason) => assert!(reason.contains("not made by `icons.pixels`"), "{reason}"),
            other => panic!("a failure, got {other:?}"),
        }
    }

    /// The key of a value of `icons.pixels` is the number it stores, so equal values have equal keys and no pixels are
    /// hashed. A flipped byte keeps the number, and `decode` refuses it when the number is not held yet. Other bytes
    /// are hashed whole, so they have other keys.
    #[test]
    fn the_key_is_the_number_a_value_stores_and_other_bytes_are_hashed_whole() {
        let bytes = two_pixels();
        assert_eq!(content_key(&bytes), content_key(&bytes.clone()));
        let mut other = bytes.clone();
        *other.last_mut().expect("a byte") ^= 1;
        assert_eq!(content_key(&bytes), content_key(&other));
        assert!(pixels::decode(&other).is_err(), "a flipped value is refused");
        assert_ne!(content_key(b"KPIX\x01\x01"), content_key(b"KPIX\x01\x01\x00"));
    }

    /// A path that reads like a key is a path: it is asked of the worker and read from the disk, and it is not the
    /// picture of the same number of pixels.
    #[test]
    fn a_path_that_looks_like_a_key_is_still_a_path() {
        let mut images = images();
        let bytes = two_pixels();
        let number = 0x0123_4567_89ab_cdef;
        let _ = ready(images.pixels(number, &bytes));
        assert_eq!(images.get("pixels:0123456789abcdef"), State::Loading, "a path is read");
        assert!(images.loading());
        let mut loaded = Vec::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while loaded.is_empty() && std::time::Instant::now() < deadline {
            loaded = images.take_loaded();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(
            loaded,
            [Loaded { key: Key::Path("pixels:0123456789abcdef".into()), failed: Some("the file is missing".into()) }]
        );
        assert_ne!(Key::Path("pixels:0123456789abcdef".into()), Key::Pixels(number));
    }

    /// A pixel picture is not a computed path: it is not listed as one, it is not loading, and no worker has a job for it.
    #[test]
    fn a_pixel_picture_is_not_a_computed_path() {
        let mut images = images();
        let bytes = two_pixels();
        let _ = images.pixels(content_key(&bytes), &bytes);
        assert!(images.computed_paths().is_empty());
        assert_eq!(images.computed_held(), 0);
        assert!(!images.loading());
        assert!(images.take_loaded().is_empty());
        assert_eq!(images.held(), 1, "the picture is held, though");
    }

    /// A picture that no element shows any more is freed, and a call with its key decodes the value again.
    #[test]
    fn a_pixel_picture_that_is_no_longer_shown_is_freed() {
        let mut images = images();
        let bytes = two_pixels();
        let key = content_key(&bytes);
        let _ = images.pixels(key, &bytes);
        images.release_pixels(|_| false);
        assert_eq!(images.held(), 0);
        let other = pixels::pixels(&[9u8; 3], 1, 1, 3, pixels::Layout::Rgb, 16);
        assert_eq!(ready(images.pixels(key, &other)).width, 1, "the value is decoded again");
    }

    /// The outcome of a key is the one of its picture: ready or failed, and none before it is asked for.
    #[test]
    fn the_outcome_of_a_key_is_the_outcome_of_its_picture() {
        let mut images = images();
        let bytes = two_pixels();
        let key = Key::Pixels(content_key(&bytes));
        assert_eq!(images.outcome_of(&key), None);
        let _ = images.pixels(content_key(&bytes), &bytes);
        assert_eq!(images.outcome_of(&key), Some(Ok(())));
        let broken = pixels::pixels(&[0u8; 1], 1, 1, 4, pixels::Layout::Rgba, 16);
        let _ = images.pixels(content_key(&broken), &broken);
        assert!(matches!(images.outcome_of(&Key::Pixels(content_key(&broken))), Some(Err(_))));
    }

    /// A value that is broken when it is made is reported once by `take_loaded`, with its reason, and not again.
    #[test]
    fn a_broken_pixel_picture_is_reported_once_by_take_loaded() {
        let mut images = images();
        let broken = pixels::pixels(&[0u8; 13], 2, 2, 8, pixels::Layout::Rgb, 16);
        let key = content_key(&broken);
        let _ = images.pixels(key, &broken);
        let _ = images.pixels(key, &broken);
        assert_eq!(
            images.take_loaded(),
            [Loaded { key: Key::Pixels(key), failed: Some("the data has 13 bytes, 14 are needed".into()) }]
        );
        assert!(images.take_loaded().is_empty(), "reported once");
    }

    /// The pictures of pixels are carried to the next generation as the files are, and a carried one answers a call with
    /// its key without a decode.
    #[test]
    fn pixel_pictures_are_carried_to_the_next_generation() {
        let mut first = images();
        let bytes = two_pixels();
        let key = content_key(&bytes);
        let _ = first.pixels(key, &bytes);
        let carried = first.carried();
        assert!(carried.iter().any(|(k, _)| *k == Key::Pixels(key)), "{carried:?}");
        let mut second = images();
        second.carry(carried);
        let other = pixels::pixels(&[9u8; 3], 1, 1, 3, pixels::Layout::Rgb, 16);
        assert_eq!(ready(second.pixels(key, &other)).width, 2, "the carried picture is kept");
    }

    /// The texture size of the device holds for pixel pictures too: one that is over it fails at once when the value is
    /// made after the size is known, and one made before fails when the size is known, once.
    #[test]
    fn a_pixel_picture_over_the_texture_limit_fails() {
        let mut images = images();
        let bytes = two_pixels();
        let key = content_key(&bytes);
        assert_eq!(ready(images.pixels(key, &bytes)).width, 2);
        let failed = images.set_texture_limit(1);
        let reason = "the picture is 2 x 1 pixels, larger than the device's texture size";
        assert_eq!(failed, [Loaded { key: Key::Pixels(key), failed: Some(reason.into()) }]);
        assert_eq!(images.pixels(key, &bytes), State::Failed(reason.into()));
        assert!(images.set_texture_limit(1).is_empty(), "a failure is reported once");
        let other = pixels::pixels(&[9u8; 6], 2, 1, 6, pixels::Layout::Rgb, 16);
        assert_eq!(images.pixels(content_key(&other), &other), State::Failed(reason.into()));
    }
}
