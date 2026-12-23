//! The pictures of the golden case `inspect/record` against each other (ADR 0085). The golden runner checks that `kachel`
//! still writes these files; here they are compared: the same recording gives the same picture, and a frame that `record`
//! draws after the motion is the picture `screenshot` takes at that moment.

use std::fs::{self, File};
use std::io::BufReader;
use std::path::PathBuf;

fn case(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/inspect/record").join(name)
}

/// Width, height and straight RGBA8 pixels.
fn read(name: &str) -> (usize, usize, Vec<u8>) {
    let file = File::open(case(name)).expect("the picture is there");
    let mut reader = png::Decoder::new(BufReader::new(file)).read_info().expect("a PNG");
    let mut pixels = vec![0; reader.output_buffer_size().expect("a size")];
    let info = reader.next_frame(&mut pixels).expect("a frame");
    assert_eq!((info.color_type, info.bit_depth), (png::ColorType::Rgba, png::BitDepth::Eight), "{name}");
    (info.width as usize, info.height as usize, pixels)
}

#[test]
fn the_same_recording_gives_the_same_picture() {
    assert_eq!(fs::read(case("open.png")).unwrap(), fs::read(case("open-again.png")).unwrap());
}

#[test]
fn the_last_frame_of_a_strip_is_the_screenshot_at_rest() {
    const BACKGROUND: i32 = 0x5a;
    let (strip_w, strip_h, strip) = read("open.png");
    let (w, h, panel) = read("panel-rest.png");
    // The panel's crop is the bottom of the last cell; its left edge is that of the last label.
    let right = strip_w - w;
    let left = (0..=right).rev().find(|x| (0..h).all(|y| same(&strip, strip_w, *x, strip_h - h + y, &panel, w, y)));
    assert!(left.is_some(), "the last cell of the strip holds the panel as `screenshot` shows it");

    /// Whether a row of the panel, over the background, is the row of the strip at (x, y), within a rounding step.
    fn same(strip: &[u8], strip_w: usize, x: usize, y: usize, panel: &[u8], w: usize, row: usize) -> bool {
        (0..w).all(|dx| {
            let shown = &strip[(y * strip_w + x + dx) * 4..][..4];
            let pixel = &panel[(row * w + dx) * 4..][..4];
            let alpha = i32::from(pixel[3]);
            (0..3).all(|c| {
                let expected = (i32::from(pixel[c]) * alpha + BACKGROUND * (255 - alpha)) / 255;
                (expected - i32::from(shown[c])).abs() <= 2
            })
        })
    }
}
