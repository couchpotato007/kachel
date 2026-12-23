//! The film strip of `record` (ADR 0085, #186): the choice of the frames, the box of what changes, and the picture
//! that puts the frames in a grid. Pure functions over times and premultiplied frames; the inspector feeds them the
//! samples it took.

use kachel_render::Frame;

/// The colour the picture is drawn on, straight RGBA: a mid grey that shows both dark and light surfaces.
pub(crate) const BACKGROUND: [u8; 4] = [0x5a, 0x5a, 0x5a, 0xff];
/// The longer side of the picture at most, in device pixels; above it the crops are reduced (ADR 0085).
pub(crate) const MAX_SIDE: u32 = 2000;
/// The space between cells, and between the surfaces of a cell, in device pixels.
const GAP: u32 = 8;
/// The scale of the label font: each dot of the 5x7 glyphs is this many pixels.
const LABEL_SCALE: u32 = 2;
const GLYPH_W: u32 = 5;
const GLYPH_H: u32 = 7;
const GLYPH_ADVANCE: u32 = 6;
/// The height of a label, and the space below it.
const LABEL_H: u32 = GLYPH_H * LABEL_SCALE + GAP / 2;

/// A rectangle in device pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rect {
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) w: u32,
    pub(crate) h: u32,
}

/// Chooses the samples of the frames (ADR 0085). `times` are the fake times of the samples in order, the first
/// being the frame before the action and the last the frame at rest. The frames are the first sample, then the
/// sample nearest to `i * rest / (frames - 1)` for each `i` from 1 to `frames - 1`, the last one at rest. A sample
/// is taken once, so a short motion gives fewer frames. Returns the indexes in order.
pub(crate) fn choose(times: &[i64], frames: usize) -> Vec<usize> {
    let Some(last) = times.len().checked_sub(1) else {
        return Vec::new();
    };
    let mut taken = vec![false; times.len()];
    taken[0] = true;
    taken[last] = true;
    let rest = times[last];
    for i in 1..frames {
        let target = i as i64 * rest / (frames as i64 - 1);
        // The nearest sample; on a tie the later one, so that a change without motion keeps the frame after it.
        let nearest = (0..times.len()).min_by_key(|&j| ((times[j] - target).abs(), std::cmp::Reverse(j)));
        if let Some(j) = nearest {
            taken[j] = true;
        }
    }
    (0..times.len()).filter(|&j| taken[j]).collect()
}

/// The box of the pixels that `changed` marks on a canvas of `w` x `h`, grown by `pad` on each side and clipped to
/// the canvas. None when nothing is marked.
pub(crate) fn change_box(w: u32, h: u32, changed: impl Fn(u32, u32) -> bool, pad: u32) -> Option<Rect> {
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    let mut any = false;
    for y in 0..h {
        for x in 0..w {
            if changed(x, y) {
                any = true;
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    if !any {
        return None;
    }
    let x = x0.saturating_sub(pad);
    let y = y0.saturating_sub(pad);
    let x_end = (x1 + pad).min(w);
    let y_end = (y1 + pad).min(h);
    Some(Rect { x, y, w: x_end - x, h: y_end - y })
}

/// The size of one cell: as wide as its widest surface or label, and as high as the label and the surfaces stacked.
fn cell_size(slots: &[(u32, u32)]) -> (u32, u32) {
    let width = slots.iter().map(|&(w, _)| w).max().unwrap_or(0).max(label_width("before"));
    let stacked: u32 = slots.iter().map(|&(_, h)| h).sum();
    (width, LABEL_H + stacked + GAP * (slots.len() as u32).saturating_sub(1))
}

/// The picture size of cells of `cells` that hold the surfaces of `slots` (device pixels each, in order). Every
/// cell has the label above, then the surfaces stacked; the cells are laid out in `columns` columns, as square as
/// the count allows. Returns the width and height, and the number of columns.
pub(crate) fn grid(slots: &[(u32, u32)], cells: usize) -> (u32, u32, usize) {
    let (cell_w, cell_h) = cell_size(slots);
    let mut best: Option<(u32, u32, usize)> = None;
    let mut best_ratio = f64::MAX;
    for columns in 1..=cells.max(1) {
        let rows = cells.max(1).div_ceil(columns) as u32;
        let w = columns as u32 * cell_w + (columns as u32 - 1) * GAP;
        let h = rows * cell_h + (rows - 1) * GAP;
        let ratio = f64::from(w.max(h)) / f64::from(w.min(h).max(1));
        if ratio < best_ratio {
            best_ratio = ratio;
            best = Some((w, h, columns));
        }
    }
    best.unwrap_or((0, 0, 1))
}

/// The sizes of the surfaces of `slots` reduced by `factor`, with the smallest factor that keeps the picture within
/// `MAX_SIDE`.
pub(crate) fn factor_for(slots: &[(u32, u32)], cells: usize) -> u32 {
    let mut factor = 1;
    loop {
        let reduced: Vec<(u32, u32)> = slots.iter().map(|&(w, h)| (w.div_ceil(factor), h.div_ceil(factor))).collect();
        let (w, h, _) = grid(&reduced, cells);
        if (w <= MAX_SIDE && h <= MAX_SIDE) || factor > MAX_SIDE {
            return factor;
        }
        factor += 1;
    }
}

/// The pixels of `frame` in `rect`. Outside the frame, or without a frame, they are transparent black.
pub(crate) fn crop(frame: Option<&Frame>, rect: Rect) -> Frame {
    let mut pixels = vec![0u8; rect.w as usize * rect.h as usize * 4];
    if let Some(frame) = frame {
        for y in 0..rect.h.min(frame.height.saturating_sub(rect.y)) {
            for x in 0..rect.w.min(frame.width.saturating_sub(rect.x)) {
                let from = ((rect.y + y) as usize * frame.width as usize + (rect.x + x) as usize) * 4;
                let at = (y as usize * rect.w as usize + x as usize) * 4;
                pixels[at..at + 4].copy_from_slice(&frame.pixels[from..from + 4]);
            }
        }
    }
    Frame { width: rect.w, height: rect.h, pixels }
}

/// The premultiplied pixel (x, y) of `frame`; transparent black outside it or without a frame.
pub(crate) fn pixel(frame: Option<&Frame>, x: u32, y: u32) -> [u8; 4] {
    match frame {
        Some(frame) if x < frame.width && y < frame.height => {
            let at = (y as usize * frame.width as usize + x as usize) * 4;
            [frame.pixels[at], frame.pixels[at + 1], frame.pixels[at + 2], frame.pixels[at + 3]]
        }
        _ => [0; 4],
    }
}

/// A frame reduced by `factor` with a box filter over premultiplied pixels: each output pixel is the mean of the
/// input pixels it covers (the cells at the right and bottom edge may cover fewer).
pub(crate) fn reduce(frame: &Frame, factor: u32) -> Frame {
    if factor <= 1 {
        return frame.clone();
    }
    let width = frame.width.div_ceil(factor);
    let height = frame.height.div_ceil(factor);
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    for y in 0..height {
        for x in 0..width {
            let mut sum = [0u32; 4];
            let mut count = 0u32;
            for sy in y * factor..((y + 1) * factor).min(frame.height) {
                for sx in x * factor..((x + 1) * factor).min(frame.width) {
                    let at = (sy as usize * frame.width as usize + sx as usize) * 4;
                    for (channel, total) in sum.iter_mut().enumerate() {
                        *total += u32::from(frame.pixels[at + channel]);
                    }
                    count += 1;
                }
            }
            let at = (y as usize * width as usize + x as usize) * 4;
            for (channel, total) in sum.iter().enumerate() {
                pixels[at + channel] = (total / count.max(1)) as u8;
            }
        }
    }
    Frame { width, height, pixels }
}

/// The pixels of a label of `text` at `LABEL_SCALE`, in device pixels.
pub(crate) fn label_width(text: &str) -> u32 {
    let chars = text.chars().count() as u32;
    if chars == 0 {
        return 0;
    }
    (chars - 1) * GLYPH_ADVANCE * LABEL_SCALE + GLYPH_W * LABEL_SCALE
}

/// The 5x7 glyph of a character the labels use: one row per line, the five dots of a row in the low bits, the left
/// one highest.
fn glyph(c: char) -> Option<[u8; 7]> {
    Some(match c {
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111],
        '3' => [0b11111, 0b00010, 0b00100, 0b00010, 0b00001, 0b10001, 0b01110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
        'b' => [0b10000, 0b10000, 0b10110, 0b11001, 0b10001, 0b10001, 0b11110],
        'e' => [0b00000, 0b00000, 0b01110, 0b10001, 0b11111, 0b10000, 0b01110],
        'f' => [0b00110, 0b01001, 0b01000, 0b11100, 0b01000, 0b01000, 0b01000],
        'm' => [0b00000, 0b00000, 0b11010, 0b10101, 0b10101, 0b10001, 0b10001],
        'o' => [0b00000, 0b00000, 0b01110, 0b10001, 0b10001, 0b10001, 0b01110],
        'r' => [0b00000, 0b00000, 0b10110, 0b11001, 0b10000, 0b10000, 0b10000],
        's' => [0b00000, 0b00000, 0b01111, 0b10000, 0b01110, 0b00001, 0b11110],
        _ => return None,
    })
}

/// One cell of the picture: the label, and the surfaces that changed, each as its crop or `None` when it is not shown.
pub(crate) struct Cell {
    pub(crate) label: String,
    pub(crate) slots: Vec<Option<Frame>>,
}

/// Draws the cells in a grid on the background (ADR 0085). `slots` are the sizes of the surfaces, reduced already;
/// the cells hold their crops in the same places, so that every cell has the same layout. The result is opaque.
pub(crate) fn compose(cells: &[Cell], slots: &[(u32, u32)]) -> Frame {
    let (width, height, columns) = grid(slots, cells.len());
    let mut canvas = Frame { width, height, pixels: BACKGROUND.repeat(width as usize * height as usize) };
    let (cell_w, cell_h) = cell_size(slots);
    for (index, cell) in cells.iter().enumerate() {
        let x0 = (index % columns) as u32 * (cell_w + GAP);
        let y0 = (index / columns) as u32 * (cell_h + GAP);
        draw_label(&mut canvas, &cell.label, x0, y0);
        let mut y = y0 + LABEL_H;
        for (slot, &(_, h)) in cell.slots.iter().zip(slots) {
            if let Some(frame) = slot {
                over(&mut canvas, frame, x0, y);
            }
            y += h + GAP;
        }
    }
    canvas
}

/// Draws `text` in white at `LABEL_SCALE`, its top left at (x, y). Characters without a glyph are left out.
fn draw_label(canvas: &mut Frame, text: &str, x: u32, y: u32) {
    let mut pen = x;
    for c in text.chars() {
        if let Some(rows) = glyph(c) {
            for (dy, row) in rows.iter().enumerate() {
                for dx in 0..GLYPH_W {
                    if row >> (GLYPH_W - 1 - dx) & 1 == 1 {
                        for sy in 0..LABEL_SCALE {
                            for sx in 0..LABEL_SCALE {
                                let px = pen + dx * LABEL_SCALE + sx;
                                let py = y + dy as u32 * LABEL_SCALE + sy;
                                put(canvas, px, py, [0xff, 0xff, 0xff, 0xff]);
                            }
                        }
                    }
                }
            }
        }
        pen += GLYPH_ADVANCE * LABEL_SCALE;
    }
}

fn put(canvas: &mut Frame, x: u32, y: u32, rgba: [u8; 4]) {
    if x < canvas.width && y < canvas.height {
        let at = (y as usize * canvas.width as usize + x as usize) * 4;
        canvas.pixels[at..at + 4].copy_from_slice(&rgba);
    }
}

/// Composites the premultiplied `src` over `canvas` at (x, y), clipped to the canvas.
fn over(canvas: &mut Frame, src: &Frame, x: u32, y: u32) {
    for sy in 0..src.height {
        for sx in 0..src.width {
            let (dx, dy) = (x + sx, y + sy);
            if dx >= canvas.width || dy >= canvas.height {
                continue;
            }
            let from = (sy as usize * src.width as usize + sx as usize) * 4;
            let at = (dy as usize * canvas.width as usize + dx as usize) * 4;
            let alpha = 255 - u32::from(src.pixels[from + 3]);
            for channel in 0..4 {
                let value =
                    u32::from(src.pixels[from + channel]) + u32::from(canvas.pixels[at + channel]) * alpha / 255;
                canvas.pixels[at + channel] = value.min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(width: u32, height: u32, rgba: [u8; 4]) -> Frame {
        Frame { width, height, pixels: rgba.repeat(width as usize * height as usize) }
    }

    #[test]
    fn a_motion_takes_the_first_frame_the_rest_and_the_nearest_between() {
        // Samples every 16 ms, the rest at 96 ms: 4 frames are 0, 32, 64 and 96 ms.
        let times: Vec<i64> = (0..=6).map(|i| i * 16).collect();
        let chosen = choose(&times, 4);
        assert_eq!(chosen.iter().map(|&i| times[i]).collect::<Vec<_>>(), vec![0, 32, 64, 96]);
    }

    #[test]
    fn a_short_motion_gives_fewer_frames_and_a_sample_is_taken_once() {
        // Rest at 16 ms with 12 frames asked: the samples 0, 16 ms are all there is.
        let times = [0, 8, 16];
        assert_eq!(choose(&times, 12), vec![0, 1, 2]);
        // The same sample is never repeated, however many frames are asked.
        let times = [0, 16];
        assert_eq!(choose(&times, 12), vec![0, 1]);
    }

    #[test]
    fn a_change_without_motion_gives_the_frame_before_and_after() {
        assert_eq!(choose(&[0, 0], 12), vec![0, 1]);
    }

    #[test]
    fn no_samples_give_no_frames() {
        assert!(choose(&[], 12).is_empty());
    }

    #[test]
    fn the_box_of_the_change_is_grown_and_clipped_to_the_canvas() {
        let changed = |x: u32, y: u32| (x, y) == (5, 5) || (x, y) == (6, 7);
        assert_eq!(change_box(20, 20, changed, 2), Some(Rect { x: 3, y: 3, w: 6, h: 7 }));
        // At the corner the box stops at the canvas edge.
        let corner = |x: u32, y: u32| (x, y) == (0, 0);
        assert_eq!(change_box(10, 10, corner, 4), Some(Rect { x: 0, y: 0, w: 5, h: 5 }));
    }

    #[test]
    fn nothing_changed_gives_no_box() {
        assert_eq!(change_box(10, 10, |_, _| false, 8), None);
    }

    #[test]
    fn the_cells_are_laid_out_as_square_as_the_count_allows() {
        // Cells of 100 x 68 (a label of 18 above a 50 px surface): 3 columns and 4 rows make 316 x 296,
        // nearly square; 4 columns and 3 rows make 424 x 220.
        let slots = [(100, 50)];
        let (width, height, columns) = grid(&slots, 12);
        assert_eq!(columns, 3);
        assert_eq!((width, height), (316, 296));
    }

    #[test]
    fn reducing_takes_the_mean_of_the_pixels_it_covers() {
        let mut frame = solid(3, 2, [0, 0, 0, 0]);
        for y in 0..2u32 {
            for x in 0..2u32 {
                let at = (y as usize * 3 + x as usize) * 4;
                frame.pixels[at..at + 4].copy_from_slice(&[(x * 100) as u8, 0, 0, 200]);
            }
        }
        let reduced = reduce(&frame, 2);
        assert_eq!((reduced.width, reduced.height), (2, 1));
        // The first output pixel covers the 2 x 2 block, red 0 and 100 in equal parts: (0 + 100 + 0 + 100) / 4 = 50.
        assert_eq!(&reduced.pixels[0..4], &[50, 0, 0, 200]);
        // The second covers the column x = 2 only, which is transparent black: its mean is the same transparent black.
        assert_eq!(&reduced.pixels[4..8], &[0, 0, 0, 0]);
    }

    #[test]
    fn a_crop_keeps_the_pixels_inside_the_frame_and_is_transparent_outside() {
        let red = solid(2, 2, [255, 0, 0, 255]);
        let cropped = crop(Some(&red), Rect { x: 1, y: 1, w: 2, h: 2 });
        assert_eq!((cropped.width, cropped.height), (2, 2));
        assert_eq!(&cropped.pixels[0..4], &[255, 0, 0, 255]);
        assert_eq!(&cropped.pixels[4..8], &[0, 0, 0, 0]);
        assert_eq!(pixel(Some(&red), 5, 0), [0; 4]);
        assert_eq!(pixel(None, 0, 0), [0; 4]);
    }

    #[test]
    fn the_factor_keeps_the_picture_within_the_limit() {
        let slots = [(3000, 40)];
        let factor = factor_for(&slots, 1);
        let reduced: Vec<(u32, u32)> = slots.iter().map(|&(w, h)| (w.div_ceil(factor), h.div_ceil(factor))).collect();
        let (w, h, _) = grid(&reduced, 1);
        assert!(w <= MAX_SIDE && h <= MAX_SIDE, "{w}x{h} with factor {factor}");
        assert!(factor >= 2);
    }

    #[test]
    fn the_picture_is_opaque_and_holds_the_crops_at_their_places() {
        let red = solid(4, 4, [255, 0, 0, 255]);
        let cells = [Cell { label: "before".into(), slots: vec![Some(red)] }];
        let picture = compose(&cells, &[(4, 4)]);
        assert_eq!(picture.pixels.len(), picture.width as usize * picture.height as usize * 4);
        assert!(picture.pixels.chunks(4).all(|px| px[3] == 255));
        // The crop starts below the label: the first pixel of it is red.
        let top = (LABEL_H as usize * picture.width as usize) * 4;
        assert_eq!(&picture.pixels[top..top + 4], &[255, 0, 0, 255]);
    }

    #[test]
    fn a_surface_that_is_not_shown_stays_background() {
        let cells = [Cell { label: "after".into(), slots: vec![None] }];
        let picture = compose(&cells, &[(4, 4)]);
        let top = (LABEL_H as usize * picture.width as usize) * 4;
        assert_eq!(&picture.pixels[top..top + 4], &BACKGROUND);
    }
}
