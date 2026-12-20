//! Headless rendering for the shell (SPEC section 10.5, ADR 0018): taffy lays out a box, cosmic-text shapes and
//! rasterizes its text with the bundled font, tiny-skia composes the pixels. Output is premultiplied RGBA8.

pub mod paint;

pub use paint::{line_height, text_size, Painter};

pub use cosmic_text::FontSystem;

use cosmic_text::{
    Attrs, Buffer, CacheKeyFlags, Color, Family, Metrics, Shaping, SwashCache, Wrap,
};
use taffy::prelude::*;
pub use tiny_skia::Pixmap;
use tiny_skia::{Color as SkColor, Paint, Rect, Transform};

/// The bundled face (DejaVu Sans, see `fonts/LICENSE`). It is the only font the renderer loads.
pub const FONT_DATA: &[u8] = include_bytes!("../fonts/DejaVuSans.ttf");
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

/// The part of `frame` at (`x`, `y`) with the size `w` x `h`, in pixels. None if it is empty or not inside the frame.
pub fn crop(frame: &Pixmap, x: u32, y: u32, w: u32, h: u32) -> Option<Pixmap> {
    let rect = tiny_skia::IntRect::from_xywh(i32::try_from(x).ok()?, i32::try_from(y).ok()?, w, h)?;
    frame.clone_rect(rect)
}

/// A font system whose database holds exactly the bundled face. System fonts are never read.
pub fn font_system() -> FontSystem {
    let mut db = fontdb::Database::new();
    db.load_font_data(FONT_DATA.to_vec());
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
    let padding = taffy::Rect {
        left: length(PADDING),
        right: length(PADDING),
        top: length(PADDING),
        bottom: length(PADDING),
    };
    let text_node = tree
        .new_leaf(Style {
            padding,
            size: Size {
                width: percent(1.0),
                height: percent(1.0),
            },
            ..Default::default()
        })
        .expect("taffy leaf");
    let root = tree
        .new_with_children(
            Style {
                size: Size {
                    width: length(BOX_WIDTH as f32),
                    height: length(BOX_HEIGHT as f32),
                },
                ..Default::default()
            },
            &[text_node],
        )
        .expect("taffy root");
    tree.compute_layout(
        root,
        Size {
            width: AvailableSpace::Definite(BOX_WIDTH as f32),
            height: AvailableSpace::Definite(BOX_HEIGHT as f32),
        },
    )
    .expect("taffy layout");
    let text_layout = tree.layout(text_node).expect("taffy text layout");
    let origin_x = text_layout.location.x + text_layout.padding.left;
    let origin_y = text_layout.location.y + text_layout.padding.top;
    let content_width =
        text_layout.size.width - text_layout.padding.left - text_layout.padding.right;
    let content_height =
        text_layout.size.height - text_layout.padding.top - text_layout.padding.bottom;

    let mut cache = SwashCache::new();
    let mut buffer = Buffer::new(fs, Metrics::new(FONT_SIZE, LINE_HEIGHT));
    let mut buffer = buffer.borrow_with(fs);
    buffer.set_size(Some(content_width), Some(content_height));
    buffer.set_wrap(Wrap::None);
    let attrs = Attrs::new()
        .family(Family::Name(FONT_FAMILY))
        .cache_key_flags(CacheKeyFlags::DISABLE_HINTING);
    buffer.set_text(text, &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(false);
    let line_count = buffer.layout_runs().count();

    let mut pixmap = Pixmap::new(BOX_WIDTH, BOX_HEIGHT).expect("pixmap size");
    pixmap.fill(SkColor::WHITE);
    buffer.draw(&mut cache, Color::rgb(0, 0, 0), |x, y, w, h, color| {
        let mut paint = Paint::default();
        paint.set_color_rgba8(color.r(), color.g(), color.b(), color.a());
        if let Some(rect) =
            Rect::from_xywh(origin_x + x as f32, origin_y + y as f32, w as f32, h as f32)
        {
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
