//! Headless rendering for the shell (SPEC section 10.5, ADR 0018): taffy lays out a box, cosmic-text shapes and
//! rasterizes its text with the bundled font, tiny-skia composes the pixels. Output is premultiplied RGBA8.

pub mod gpu;
pub mod paint;

pub use gpu::Gpu;
pub use paint::{cpu, line_height, text_size, Command, DrawList, Measure, Painter};

pub use cosmic_text::FontSystem;

use std::cell::RefCell;
use std::ffi::OsStr;
use std::mem::ManuallyDrop;

/// Which renderer draws a list: the CPU path or the GPU path (ADR 0060).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Renderer {
    Cpu,
    Gpu,
}

/// Why a list could not be drawn with the renderer that was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderError {
    /// `KACHEL_RENDERER` names no renderer (E0024).
    UnknownRenderer(String),
    /// The GPU renderer has no usable adapter or device; the reason is the error of wgpu (E0028).
    NoAdapter(String),
}

impl RenderError {
    /// The diagnostic code of the error.
    pub fn code(&self) -> &'static str {
        match self {
            RenderError::UnknownRenderer(_) => "E0024",
            RenderError::NoAdapter(_) => "E0028",
        }
    }

    /// The message after the code, without the `error[CODE]: ` prefix.
    pub fn message(&self) -> String {
        match self {
            RenderError::UnknownRenderer(name) => format!("unknown renderer `{name}`: use cpu or gpu"),
            RenderError::NoAdapter(reason) => format!("no usable GPU adapter: {reason}"),
        }
    }
}

/// The renderer that the value of `KACHEL_RENDERER` names: `cpu` or `gpu`, and the CPU path when it is not set (the
/// default until M4-12).
pub fn renderer_from(value: Option<&OsStr>) -> Result<Renderer, RenderError> {
    match value.map(|v| v.to_string_lossy().into_owned()) {
        None => Ok(Renderer::Cpu),
        Some(name) if name == "cpu" => Ok(Renderer::Cpu),
        Some(name) if name == "gpu" => Ok(Renderer::Gpu),
        Some(name) => Err(RenderError::UnknownRenderer(name)),
    }
}

thread_local! {
    /// The GPU of this thread, created on first use. A failure is kept too, so that every render reports it.
    /// `ManuallyDrop`: wgpu panics when its queue is dropped during the destruction of thread-local storage, so the GPU
    /// is never dropped there; the process end releases it.
    static GPU: RefCell<ManuallyDrop<Option<Result<Gpu, String>>>> = const { RefCell::new(ManuallyDrop::new(None)) };
}

/// Draws `list` with the renderer `KACHEL_RENDERER` names (read at each call).
pub fn render(list: &DrawList, fs: &mut FontSystem) -> Result<Frame, RenderError> {
    match renderer_from(std::env::var_os("KACHEL_RENDERER").as_deref())? {
        Renderer::Cpu => Ok(cpu::render(list, fs)),
        Renderer::Gpu => with_gpu(Gpu::new, |gpu| Ok(gpu.render(list, fs))),
    }
}

/// Runs `f` on the GPU of this thread, the one process GPU (ADR 0063). `create` makes it on the first use; if that fails,
/// every use reports the reason (E0028).
pub fn with_gpu<R>(
    create: impl FnOnce() -> Result<Gpu, String>,
    f: impl FnOnce(&mut Gpu) -> Result<R, RenderError>,
) -> Result<R, RenderError> {
    GPU.with(|slot| {
        let mut slot = slot.borrow_mut();
        match (*slot).get_or_insert_with(create) {
            Ok(gpu) => f(gpu),
            Err(reason) => Err(RenderError::NoAdapter(reason.clone())),
        }
    })
}

use cosmic_text::{Attrs, Buffer, CacheKeyFlags, Color, Family, Metrics, Shaping, SwashCache, Wrap};
use taffy::prelude::*;
pub use tiny_skia::Pixmap;
use tiny_skia::{Color as SkColor, Paint, Rect, Transform};

/// The bundled faces (DejaVu Sans regular and bold, see `fonts/LICENSE`). They are the only fonts the renderer loads.
pub const FONT_DATA: &[u8] = include_bytes!("../fonts/DejaVuSans.ttf");
/// The bold face of the bundled family (weight 700, ADR 0033).
pub const FONT_DATA_BOLD: &[u8] = include_bytes!("../fonts/DejaVuSans-Bold.ttf");
/// The family name of the bundled face, as stored in the font.
pub const FONT_FAMILY: &str = "DejaVu Sans";
/// Width and height of the spike box in pixels.
pub const BOX_WIDTH: u32 = 200;
pub const BOX_HEIGHT: u32 = 40;
/// The text drawn by the spike.
pub const SPIKE_TEXT: &str = "Kachel 12:34";

const PADDING: f32 = 4.0;
const FONT_SIZE: f32 = 18.0;
const LINE_HEIGHT: f32 = 22.0;

/// A rendered surface: `width` x `height` device pixels, premultiplied RGBA8, row-major, without padding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Frame {
    /// Wraps the pixels of a pixmap.
    pub fn from_pixmap(pixmap: Pixmap) -> Frame {
        let (width, height) = (pixmap.width(), pixmap.height());
        Frame { width, height, pixels: pixmap.take() }
    }

    /// The frame as PNG bytes (the same encoder as `Pixmap::encode_png`).
    pub fn encode_png(&self) -> Result<Vec<u8>, String> {
        let size = tiny_skia::IntSize::from_wh(self.width, self.height).ok_or("an empty frame")?;
        let pixmap = Pixmap::from_vec(self.pixels.clone(), size).ok_or("a frame of the wrong size")?;
        pixmap.encode_png().map_err(|e| e.to_string())
    }
}

/// The part of `frame` at (`x`, `y`) with the size `w` x `h`, in pixels, cut to the frame. None if it is empty or not
/// inside the frame.
pub fn crop(frame: &Frame, x: u32, y: u32, w: u32, h: u32) -> Option<Frame> {
    i32::try_from(x).ok()?;
    i32::try_from(y).ok()?;
    let right = x.checked_add(w)?.min(frame.width);
    let bottom = y.checked_add(h)?.min(frame.height);
    if right <= x || bottom <= y {
        return None;
    }
    let (width, height) = (right - x, bottom - y);
    let row = width as usize * 4;
    let stride = frame.width as usize * 4;
    let mut pixels = Vec::with_capacity(row * height as usize);
    for line in y..bottom {
        let start = line as usize * stride + x as usize * 4;
        pixels.extend_from_slice(&frame.pixels[start..start + row]);
    }
    Some(Frame { width, height, pixels })
}

/// A font system whose database holds exactly the two bundled faces. System fonts are never read.
pub fn font_system() -> FontSystem {
    let mut db = fontdb::Database::new();
    db.load_font_data(FONT_DATA.to_vec());
    db.load_font_data(FONT_DATA_BOLD.to_vec());
    FontSystem::new_with_locale_and_db("en-US".into(), db)
}

/// A rendered box and the number of text lines that layout produced for it.
pub struct TextBox {
    pub pixmap: Pixmap,
    pub line_count: usize,
}

/// Lays out a fixed box with one line of text and rasterizes it: white background, black text, hinting off.
/// The text node fills the box: a leaf without a size would have zero width and wrap every glyph.
pub fn render_text_box(fs: &mut FontSystem, text: &str) -> TextBox {
    let mut tree: TaffyTree<()> = TaffyTree::new();
    let padding =
        taffy::Rect { left: length(PADDING), right: length(PADDING), top: length(PADDING), bottom: length(PADDING) };
    let text_node = tree
        .new_leaf(Style { padding, size: Size { width: percent(1.0), height: percent(1.0) }, ..Default::default() })
        .expect("taffy leaf");
    let root = tree
        .new_with_children(
            Style {
                size: Size { width: length(BOX_WIDTH as f32), height: length(BOX_HEIGHT as f32) },
                ..Default::default()
            },
            &[text_node],
        )
        .expect("taffy root");
    tree.compute_layout(
        root,
        Size { width: AvailableSpace::Definite(BOX_WIDTH as f32), height: AvailableSpace::Definite(BOX_HEIGHT as f32) },
    )
    .expect("taffy layout");
    let text_layout = tree.layout(text_node).expect("taffy text layout");
    let origin_x = text_layout.location.x + text_layout.padding.left;
    let origin_y = text_layout.location.y + text_layout.padding.top;
    let content_width = text_layout.size.width - text_layout.padding.left - text_layout.padding.right;
    let content_height = text_layout.size.height - text_layout.padding.top - text_layout.padding.bottom;

    let mut cache = SwashCache::new();
    let mut buffer = Buffer::new(fs, Metrics::new(FONT_SIZE, LINE_HEIGHT));
    let mut buffer = buffer.borrow_with(fs);
    buffer.set_size(Some(content_width), Some(content_height));
    buffer.set_wrap(Wrap::None);
    let attrs = Attrs::new().family(Family::Name(FONT_FAMILY)).cache_key_flags(CacheKeyFlags::DISABLE_HINTING);
    buffer.set_text(text, &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(false);
    let line_count = buffer.layout_runs().count();

    let mut pixmap = Pixmap::new(BOX_WIDTH, BOX_HEIGHT).expect("pixmap size");
    pixmap.fill(SkColor::WHITE);
    buffer.draw(&mut cache, Color::rgb(0, 0, 0), |x, y, w, h, color| {
        let mut paint = Paint::default();
        paint.set_color_rgba8(color.r(), color.g(), color.b(), color.a());
        if let Some(rect) = Rect::from_xywh(origin_x + x as f32, origin_y + y as f32, w as f32, h as f32) {
            pixmap.fill_rect(rect, &paint, Transform::identity(), None);
        }
    });
    TextBox { pixmap, line_count }
}

/// Renders the spike box with `SPIKE_TEXT` and encodes it as PNG.
pub fn render_spike_png() -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut fs = font_system();
    let TextBox { pixmap, .. } = render_text_box(&mut fs, SPIKE_TEXT);
    Ok(pixmap.encode_png()?)
}

/// Converts premultiplied RGBA8 pixels to the `wl_shm` ARGB8888 layout in place.
///
/// ARGB8888 is one little-endian 32-bit word per pixel, so in memory the bytes are B, G, R, A. Alpha stays
/// premultiplied, which is what compositors expect. Only the red and blue bytes change.
pub fn rgba_to_argb8888_in_place(pixels: &mut [u8]) {
    for px in pixels.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
}

/// A pixel where two renders differ: its position (x, y) and its premultiplied RGBA on each side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PixelDifference {
    pub x: u32,
    pub y: u32,
    pub interp: [u8; 4],
    pub jit: [u8; 4],
}

/// The first pixel where two PNG files of a render differ (`--backend=both`, ADR 0040). `None` when the pixels are the
/// same, or when a file does not decode (the caller then compares the bytes).
pub fn first_pixel_difference(a: &[u8], b: &[u8]) -> Option<PixelDifference> {
    let (a, b) = (Pixmap::decode_png(a).ok()?, Pixmap::decode_png(b).ok()?);
    if (a.width(), a.height()) != (b.width(), b.height()) {
        return None;
    }
    let width = a.width() as usize;
    let index = a.data().chunks(4).zip(b.data().chunks(4)).position(|(x, y)| x != y)?;
    let pixel = |data: &[u8]| -> [u8; 4] { data[index * 4..index * 4 + 4].try_into().expect("four bytes of a pixel") };
    Some(PixelDifference {
        x: (index % width) as u32,
        y: (index / width) as u32,
        interp: pixel(a.data()),
        jit: pixel(b.data()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A thread that rendered on the GPU ends without a panic: its GPU is dropped while the thread-local storage is being
    /// destroyed, which wgpu does not allow (the golden run of M4-10 panicked there). With lavapipe the render must work.
    #[test]
    fn a_thread_that_rendered_on_the_gpu_ends_without_a_panic() {
        let lavapipe = std::env::var("KACHEL_LAVAPIPE_ICD").ok();
        if let Some(icd) = &lavapipe {
            std::env::set_var("VK_ICD_FILENAMES", icd);
        }
        let handle = std::thread::spawn(move || {
            std::env::set_var("KACHEL_RENDERER", "gpu");
            let mut fs = font_system();
            let mut painter = Painter::new(&mut fs, 8, 8, 1.0, [0, 0, 0, 255]).expect("a surface");
            painter.rect(0.0, 0.0, 4.0, 4.0, 0.0, [255, 0, 0, 255]);
            let rendered = render(&painter.finish(), &mut fs);
            if lavapipe.is_some() {
                rendered.expect("the GPU renders with lavapipe");
            }
        });
        handle.join().expect("the thread ends without a panic");
    }

    #[test]
    fn renderer_is_cpu_unless_gpu_is_named() {
        assert_eq!(renderer_from(None), Ok(Renderer::Cpu));
        assert_eq!(renderer_from(Some(OsStr::new("cpu"))), Ok(Renderer::Cpu));
        assert_eq!(renderer_from(Some(OsStr::new("gpu"))), Ok(Renderer::Gpu));
    }

    #[test]
    fn unknown_renderer_is_e0024_with_the_name_in_the_message() {
        let error = renderer_from(Some(OsStr::new("gpuu"))).expect_err("an unknown name");
        assert_eq!(error.code(), "E0024");
        assert_eq!(error.message(), "unknown renderer `gpuu`: use cpu or gpu");
    }

    /// A 4x3 frame whose pixel (x, y) has the red channel `x` and the green channel `y`.
    fn grid() -> Frame {
        let mut pixels = Vec::new();
        for y in 0..3u8 {
            for x in 0..4u8 {
                pixels.extend_from_slice(&[x, y, 0, 255]);
            }
        }
        Frame { width: 4, height: 3, pixels }
    }

    #[test]
    fn crop_takes_the_rectangle_and_cuts_it_to_the_frame() {
        let inner = crop(&grid(), 1, 1, 2, 1).expect("a crop inside the frame");
        assert_eq!((inner.width, inner.height), (2, 1));
        assert_eq!(inner.pixels, [1, 1, 0, 255, 2, 1, 0, 255]);
        let cut = crop(&grid(), 3, 2, 5, 5).expect("a crop that leaves the frame");
        assert_eq!((cut.width, cut.height), (1, 1));
        assert_eq!(cut.pixels, [3, 2, 0, 255]);
    }

    #[test]
    fn crop_is_none_outside_the_frame_or_when_empty() {
        assert_eq!(crop(&grid(), 4, 0, 1, 1), None);
        assert_eq!(crop(&grid(), 0, 0, 0, 2), None);
    }

    #[test]
    fn painter_records_commands_in_order_and_the_list_has_the_scaled_size() {
        let mut fs = font_system();
        let mut painter = Painter::new(&mut fs, 10, 4, 2.0, [1, 2, 3, 4]).expect("a surface");
        painter.rect(0.0, 0.0, 5.0, 2.0, 1.0, [9, 9, 9, 255]);
        painter.text("a", 1.0, 1.0, 12.0, 400, [0, 0, 0, 255]);
        let list = painter.finish();
        assert_eq!((list.width, list.height, list.scale, list.background), (20, 8, 2.0, [1, 2, 3, 4]));
        assert_eq!(
            list.commands,
            vec![
                Command::Rect { rect: [0.0, 0.0, 5.0, 2.0], radius: 1.0, color: [9, 9, 9, 255] },
                Command::Text { text: "a".into(), x: 1.0, y: 1.0, size: 12.0, weight: 400, color: [0, 0, 0, 255] },
            ]
        );
    }

    #[test]
    fn rgba_to_argb8888_swaps_red_and_blue() {
        let mut px = [0x10, 0x20, 0x30, 0x40, 0xaa, 0xbb, 0xcc, 0xff];
        rgba_to_argb8888_in_place(&mut px);
        assert_eq!(px, [0x30, 0x20, 0x10, 0x40, 0xcc, 0xbb, 0xaa, 0xff]);
    }

    /// A 3x2 PNG filled with one colour, and the same with the red of the pixel (2, 1) changed.
    fn pngs() -> (Vec<u8>, Vec<u8>) {
        let mut a = Pixmap::new(3, 2).expect("a pixmap");
        a.fill(tiny_skia::Color::from_rgba8(10, 20, 30, 255));
        let mut b = a.clone();
        b.data_mut()[(3 + 2) * 4] = 99;
        (a.encode_png().expect("a PNG"), b.encode_png().expect("a PNG"))
    }

    #[test]
    fn first_pixel_difference_names_the_pixel_that_differs() {
        let (a, b) = pngs();
        assert_eq!(
            first_pixel_difference(&a, &b),
            Some(PixelDifference { x: 2, y: 1, interp: [10, 20, 30, 255], jit: [99, 20, 30, 255] })
        );
    }

    #[test]
    fn first_pixel_difference_is_none_for_equal_pixels_and_for_files_that_do_not_decode() {
        let (a, _) = pngs();
        assert_eq!(first_pixel_difference(&a, &a), None, "the same pixels");
        assert_eq!(first_pixel_difference(&a, b"not a png"), None, "a file that does not decode");
    }
}
