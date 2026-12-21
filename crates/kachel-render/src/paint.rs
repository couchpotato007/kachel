//! Painting for the shell (SPEC 10.5, ADR 0022): a `Painter` records the commands that elements paint, in logical pixels,
//! into a `DrawList`; a backend draws the list (`cpu::render`) into premultiplied RGBA8 pixels. Text is drawn in the
//! bundled font. Positions and sizes are logical pixels; the list's scale multiplies them when a backend draws.

use std::collections::HashMap;

use cosmic_text::{Attrs, Buffer, CacheKeyFlags, Family, FontSystem, Metrics, Shaping, Weight, Wrap};
use tiny_skia::IntSize;

use crate::FONT_FAMILY;

/// The smallest font size that is laid out and painted, in logical pixels: a text of size 0 has no line (ADR 0023).
pub const MIN_TEXT_SIZE: f32 = 1.0;

/// The height of a line of text, for a font size, in logical pixels (ADR 0022).
pub fn line_height(size: f32) -> f32 {
    size * 1.25
}

/// The face of a font weight (ADR 0033): the bold face from 600 (`s.font_semibold`), the regular face below it. The
/// database holds exactly these two faces (`font_system`).
pub fn face_weight(weight: i64) -> Weight {
    if weight >= 600 {
        Weight::BOLD
    } else {
        Weight::NORMAL
    }
}

/// The attributes of one line of text in the bundled font, at a font weight.
pub(crate) fn attrs(weight: i64) -> Attrs<'static> {
    Attrs::new()
        .family(Family::Name(FONT_FAMILY))
        .weight(face_weight(weight))
        .cache_key_flags(CacheKeyFlags::DISABLE_HINTING)
}

/// The width and height of one line of `text` at `size` and a font weight, in logical pixels. Text is never wrapped.
pub fn text_size(fs: &mut FontSystem, text: &str, size: f32, weight: i64) -> (f32, f32) {
    let size = size.max(MIN_TEXT_SIZE);
    let mut buffer = Buffer::new(fs, Metrics::new(size, line_height(size)));
    let mut buffer = buffer.borrow_with(fs);
    buffer.set_size(None, None);
    buffer.set_wrap(Wrap::None);
    buffer.set_text(text, &attrs(weight), Shaping::Advanced, None);
    buffer.shape_until_scroll(false);
    let width = buffer.layout_runs().map(|run| run.line_w).fold(0.0_f32, f32::max);
    (width, line_height(size))
}

/// The most entries a `Measure` keeps; when it is full, the cache is cleared (ADR 0064).
pub const MEASURE_LIMIT: usize = 4096;

/// The text measurement cache of a surface session (ADR 0064): the size of one line of text, by text, font size (its bits)
/// and weight. A layout asks for the sizes of its texts through it, so a frame that lays out the same texts again measures
/// nothing. It is owned by one shell generation: a hot reload starts an empty one.
#[derive(Debug, Default)]
pub struct Measure {
    sizes: HashMap<(String, u32, i64), (f32, f32)>,
    hits: u64,
    misses: u64,
}

impl Measure {
    /// `text_size` of the text, from the cache when it has the same text, size and weight, else measured and kept.
    pub fn text_size(&mut self, fs: &mut FontSystem, text: &str, size: f32, weight: i64) -> (f32, f32) {
        let key = (text.to_owned(), size.to_bits(), weight);
        if let Some(&measured) = self.sizes.get(&key) {
            self.hits += 1;
            return measured;
        }
        self.misses += 1;
        let measured = text_size(fs, text, size, weight);
        if self.sizes.len() >= MEASURE_LIMIT {
            self.sizes.clear();
        }
        self.sizes.insert(key, measured);
        measured
    }

    /// The number of measurements answered from the cache.
    pub fn hits(&self) -> u64 {
        self.hits
    }

    /// The number of measurements that ran the shaper.
    pub fn misses(&self) -> u64 {
        self.misses
    }
}

/// One recorded drawing command, in logical pixels.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// A filled rectangle `[x, y, w, h]` with corners of `radius`.
    Rect { rect: [f32; 4], radius: f32, color: [u8; 4] },
    /// The border of the rectangle `[x, y, w, h]`: widths `[top, right, bottom, left]`, corners of `radius`.
    Border { rect: [f32; 4], radius: f32, widths: [f32; 4], color: [u8; 4] },
    /// One line of text with its top left corner at (`x`, `y`), in `size` and a font `weight`.
    Text { text: String, x: f32, y: f32, size: f32, weight: i64, color: [u8; 4] },
}

/// What a surface paints: its size in device pixels, its scale, its background (straight RGBA) and the commands in paint
/// order. A backend (`cpu::render`) draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct DrawList {
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub background: [u8; 4],
    pub commands: Vec<Command>,
}

/// Records the commands of one surface: `width` x `height` logical pixels at `scale`, on the `background`.
pub struct Painter<'a> {
    fs: &'a mut FontSystem,
    list: DrawList,
}

impl<'a> Painter<'a> {
    /// A list of `width * scale` by `height * scale` pixels, with `background` (straight RGBA).
    /// Returns `None` if the size is empty or too large for a pixmap.
    pub fn new(fs: &'a mut FontSystem, width: u32, height: u32, scale: f32, background: [u8; 4]) -> Option<Self> {
        let w = (width as f32 * scale).round() as u32;
        let h = (height as f32 * scale).round() as u32;
        IntSize::from_wh(w, h)?;
        let len = (w as usize).checked_mul(4)?.checked_mul(h as usize)?;
        if len > isize::MAX as usize {
            return None;
        }
        let list = DrawList { width: w, height: h, scale, background, commands: Vec::new() };
        Some(Painter { fs, list })
    }

    /// Records one line of `text` with its top left corner at (`x`, `y`), in logical pixels, at `size` and a font `weight`,
    /// in `color` (straight RGBA).
    pub fn text(&mut self, text: &str, x: f32, y: f32, size: f32, weight: i64, color: [u8; 4]) {
        let size = size.max(MIN_TEXT_SIZE);
        self.list.commands.push(Command::Text { text: text.to_string(), x, y, size, weight, color });
    }

    /// The width and height of one line of `text` at `size` and a font weight, in logical pixels (as `text_size`).
    pub fn measure(&mut self, text: &str, size: f32, weight: i64) -> (f32, f32) {
        text_size(self.fs, text, size, weight)
    }

    /// Records a rectangle at (`x`, `y`) of `w` by `h` logical pixels, filled with `color` (straight RGBA). Its corners are
    /// rounded with `radius`, at most half the smaller side.
    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: [u8; 4]) {
        self.list.commands.push(Command::Rect { rect: [x, y, w, h], radius, color });
    }

    /// Records the border of the rectangle `[x, y, w, h]` in logical pixels, with the widths `[top, right, bottom, left]`
    /// and corners of `radius`, in `color` (straight RGBA). The border is the outer rounded rectangle without the inner
    /// one: the inner corners have the radius less the widest side, at least 0 (ADR 0033).
    pub fn border(&mut self, rect: [f32; 4], radius: f32, widths: [f32; 4], color: [u8; 4]) {
        self.list.commands.push(Command::Border { rect, radius, widths, color });
    }

    /// The recorded list of commands.
    pub fn finish(self) -> DrawList {
        self.list
    }
}

/// The CPU path of the renderer: tiny-skia fills the paths, cosmic-text rasterizes the text.
pub mod cpu {
    use cosmic_text::{Buffer, Color, FontSystem, Metrics, Shaping, SwashCache, Wrap};
    use tiny_skia::{Color as SkColor, FillRule, Paint, PathBuilder, Pixmap, Rect, Transform};

    use super::{attrs, line_height, Command, DrawList, MIN_TEXT_SIZE};
    use crate::Frame;

    /// Draws `list`: the background, then each command in order.
    pub fn render(list: &DrawList, fs: &mut FontSystem) -> Frame {
        let mut pixmap = Pixmap::new(list.width, list.height).expect("a pixmap of the list size");
        let [r, g, b, a] = list.background;
        pixmap.fill(SkColor::from_rgba8(r, g, b, a));
        let mut cache = SwashCache::new();
        let scale = list.scale;
        for command in &list.commands {
            match command {
                Command::Rect { rect: [x, y, w, h], radius, color } => {
                    let r = radius.clamp(0.0, (w.min(*h) / 2.0).max(0.0));
                    let mut path = PathBuilder::new();
                    push_rounded(&mut path, [*x, *y, x + w, y + h], r, scale);
                    fill(&mut pixmap, path, FillRule::Winding, *color);
                }
                Command::Border { rect: [x, y, w, h], radius, widths, color } => {
                    let [top, right, bottom, left] = *widths;
                    let r = radius.clamp(0.0, (w.min(*h) / 2.0).max(0.0));
                    let mut path = PathBuilder::new();
                    push_rounded(&mut path, [*x, *y, x + w, y + h], r, scale);
                    let (iw, ih) = (w - left - right, h - top - bottom);
                    if iw > 0.0 && ih > 0.0 {
                        let widest = widths.iter().copied().fold(0.0_f32, f32::max);
                        let inner_r = (r - widest).clamp(0.0, (iw.min(ih) / 2.0).max(0.0));
                        push_rounded(&mut path, [x + left, y + top, x + w - right, y + h - bottom], inner_r, scale);
                    }
                    fill(&mut pixmap, path, FillRule::EvenOdd, *color);
                }
                Command::Text { text, x, y, size, weight, color } => {
                    let text = Line { text, x: *x, y: *y, size: *size, weight: *weight, color: *color };
                    draw_text(&mut pixmap, &mut cache, fs, &text, scale);
                }
            }
        }
        Frame::from_pixmap(pixmap)
    }

    /// One line of text to draw: its text, its position, size, weight and colour (logical pixels).
    struct Line<'t> {
        text: &'t str,
        x: f32,
        y: f32,
        size: f32,
        weight: i64,
        color: [u8; 4],
    }

    fn draw_text(pixmap: &mut Pixmap, cache: &mut SwashCache, fs: &mut FontSystem, line: &Line<'_>, scale: f32) {
        let size = line.size.max(MIN_TEXT_SIZE);
        let mut buffer = Buffer::new(fs, Metrics::new(size * scale, line_height(size) * scale));
        let mut buffer = buffer.borrow_with(fs);
        buffer.set_size(None, None);
        buffer.set_wrap(Wrap::None);
        buffer.set_text(line.text, &attrs(line.weight), Shaping::Advanced, None);
        buffer.shape_until_scroll(false);
        let [r, g, b, a] = line.color;
        let (ox, oy) = (line.x * scale, line.y * scale);
        buffer.draw(cache, Color::rgba(r, g, b, a), |gx, gy, w, h, c| {
            let mut paint = Paint::default();
            paint.set_color_rgba8(c.r(), c.g(), c.b(), c.a());
            if let Some(rect) = Rect::from_xywh(ox + gx as f32, oy + gy as f32, w as f32, h as f32) {
                pixmap.fill_rect(rect, &paint, Transform::identity(), None);
            }
        });
    }

    fn fill(pixmap: &mut Pixmap, path: PathBuilder, rule: FillRule, color: [u8; 4]) {
        let Some(path) = path.finish() else {
            return;
        };
        let [r, g, b, a] = color;
        let mut paint = Paint::default();
        paint.set_color_rgba8(r, g, b, a);
        paint.anti_alias = true;
        pixmap.fill_path(&path, &paint, rule, Transform::identity(), None);
    }

    /// Appends a closed rounded rectangle to `path`: `[left, top, right, bottom]` in logical pixels, corners of `radius`
    /// logical pixels, all scaled by `scale`.
    fn push_rounded(path: &mut PathBuilder, [x0, y0, x1, y1]: [f32; 4], radius: f32, scale: f32) {
        let r = radius * scale;
        let (l, t, rt, b) = (x0 * scale, y0 * scale, x1 * scale, y1 * scale);
        path.move_to(l + r, t);
        path.line_to(rt - r, t);
        path.quad_to(rt, t, rt, t + r);
        path.line_to(rt, b - r);
        path.quad_to(rt, b, rt - r, b);
        path.line_to(l + r, b);
        path.quad_to(l, b, l, b - r);
        path.line_to(l, t + r);
        path.quad_to(l, t, l + r, t);
        path.close();
    }
}

#[cfg(test)]
mod measure_tests {
    use super::*;
    use crate::font_system;

    #[test]
    fn a_second_measurement_of_the_same_text_size_and_weight_is_a_hit() {
        let mut fs = font_system();
        let mut measure = Measure::default();
        let first = measure.text_size(&mut fs, "presses 0", 14.0, 400);
        assert_eq!((measure.hits(), measure.misses()), (0, 1));
        let second = measure.text_size(&mut fs, "presses 0", 14.0, 400);
        assert_eq!((measure.hits(), measure.misses()), (1, 1));
        assert_eq!(first, second);
        assert_eq!(first, text_size(&mut fs, "presses 0", 14.0, 400), "the cache answers what the shaper measures");
    }

    #[test]
    fn a_different_weight_or_size_or_text_is_a_miss() {
        let mut fs = font_system();
        let mut measure = Measure::default();
        measure.text_size(&mut fs, "bar", 14.0, 400);
        measure.text_size(&mut fs, "bar", 14.0, 700);
        measure.text_size(&mut fs, "bar", 15.0, 400);
        measure.text_size(&mut fs, "baz", 14.0, 400);
        assert_eq!((measure.hits(), measure.misses()), (0, 4));
    }

    #[test]
    fn a_full_cache_is_cleared_and_stays_bounded() {
        let mut fs = font_system();
        let mut measure = Measure::default();
        for i in 0..=MEASURE_LIMIT {
            measure.text_size(&mut fs, "x", 1.0 + i as f32, 400);
        }
        assert!(measure.sizes.len() < MEASURE_LIMIT, "the cache holds at most the limit: {}", measure.sizes.len());
        assert_eq!(measure.misses(), MEASURE_LIMIT as u64 + 1);
    }
}
