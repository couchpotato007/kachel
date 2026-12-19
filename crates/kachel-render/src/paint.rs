//! Painting for the shell (SPEC 10.5, ADR 0022): a premultiplied RGBA pixmap that elements paint into, with text drawn in
//! the bundled font. Positions and sizes are logical pixels; the painter multiplies them by its scale when it draws.

use cosmic_text::{Attrs, Buffer, CacheKeyFlags, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Wrap};
use tiny_skia::{Color as SkColor, Paint, Pixmap, Rect, Transform};

use crate::FONT_FAMILY;

/// The height of a line of text, for a font size, in logical pixels (ADR 0022).
pub fn line_height(size: f32) -> f32 {
    size * 1.25
}

/// The width and height of one line of `text` at `size`, in logical pixels. Text is never wrapped.
pub fn text_size(fs: &mut FontSystem, text: &str, size: f32) -> (f32, f32) {
    let mut buffer = Buffer::new(fs, Metrics::new(size, line_height(size)));
    let mut buffer = buffer.borrow_with(fs);
    buffer.set_size(None, None);
    buffer.set_wrap(Wrap::None);
    let attrs = Attrs::new()
        .family(Family::Name(FONT_FAMILY))
        .cache_key_flags(CacheKeyFlags::DISABLE_HINTING);
    buffer.set_text(text, &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(false);
    let width = buffer.layout_runs().map(|run| run.line_w).fold(0.0_f32, f32::max);
    (width, line_height(size))
}

/// Paints one surface: `width` x `height` logical pixels at `scale`, filled with the background first.
pub struct Painter<'a> {
    fs: &'a mut FontSystem,
    cache: SwashCache,
    pixmap: Pixmap,
    scale: f32,
}

impl<'a> Painter<'a> {
    /// A pixmap of `width * scale` by `height * scale` pixels, filled with `background` (straight RGBA).
    /// Returns `None` if the size is empty or too large for a pixmap.
    pub fn new(fs: &'a mut FontSystem, width: u32, height: u32, scale: f32, background: [u8; 4]) -> Option<Self> {
        let w = (width as f32 * scale).round() as u32;
        let h = (height as f32 * scale).round() as u32;
        let mut pixmap = Pixmap::new(w, h)?;
        let [r, g, b, a] = background;
        pixmap.fill(SkColor::from_rgba8(r, g, b, a));
        Some(Painter {
            fs,
            cache: SwashCache::new(),
            pixmap,
            scale,
        })
    }


    /// Draws one line of `text` with its top left corner at (`x`, `y`), in logical pixels, in `color` (straight RGBA).
    pub fn text(&mut self, text: &str, x: f32, y: f32, size: f32, color: [u8; 4]) {
        let scale = self.scale;
        let Painter {
            fs, cache, pixmap, ..
        } = self;
        let mut buffer = Buffer::new(fs, Metrics::new(size * scale, line_height(size) * scale));
        let mut buffer = buffer.borrow_with(fs);
        buffer.set_size(None, None);
        buffer.set_wrap(Wrap::None);
        let attrs = Attrs::new()
            .family(Family::Name(FONT_FAMILY))
            .cache_key_flags(CacheKeyFlags::DISABLE_HINTING);
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(false);
        let [r, g, b, a] = color;
        let (ox, oy) = (x * scale, y * scale);
        buffer.draw(cache, Color::rgba(r, g, b, a), |gx, gy, w, h, c| {
            let mut paint = Paint::default();
            paint.set_color_rgba8(c.r(), c.g(), c.b(), c.a());
            if let Some(rect) = Rect::from_xywh(ox + gx as f32, oy + gy as f32, w as f32, h as f32) {
                pixmap.fill_rect(rect, &paint, Transform::identity(), None);
            }
        });
    }

    /// The painted pixmap (premultiplied RGBA8).
    pub fn into_pixmap(self) -> Pixmap {
        self.pixmap
    }
}
