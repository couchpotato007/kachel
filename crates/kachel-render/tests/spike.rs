//! Golden test for the rendering spike. Regenerate the golden with `UPDATE_GOLDEN=1 cargo test -p kachel-render`
//! (same mechanism as the CLI golden tests).

use std::path::Path;

use kachel_render::{font_system, render_spike_png, render_text_box, FONT_FAMILY, SPIKE_TEXT};

const GOLDEN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/spike.png");

#[test]
fn spike_png_matches_golden() {
    let png = render_spike_png().expect("render");
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(Path::new(GOLDEN).parent().unwrap()).expect("golden dir");
        std::fs::write(GOLDEN, &png).expect("write golden");
        return;
    }
    let golden = std::fs::read(GOLDEN).expect("missing golden; run with UPDATE_GOLDEN=1");
    assert!(
        png == golden,
        "rendered PNG differs from {GOLDEN} ({} bytes, golden {} bytes); run with UPDATE_GOLDEN=1 to accept",
        png.len(),
        golden.len()
    );
}

#[test]
fn render_is_deterministic() {
    assert_eq!(render_spike_png().expect("first"), render_spike_png().expect("second"));
}

#[test]
fn font_database_holds_only_the_bundled_faces() {
    // The regular and the bold face of DejaVu Sans (M4-06): the database has exactly these two.
    let mut fs = font_system();
    let faces: Vec<_> = fs.db_mut().faces().collect();
    assert_eq!(faces.len(), 2, "expected exactly the two bundled faces, found {}", faces.len());
    let mut weights: Vec<u16> = faces.iter().map(|face| face.weight.0).collect();
    weights.sort_unstable();
    assert_eq!(weights, vec![400, 700], "the regular and the bold face");
    for face in &faces {
        assert!(
            face.families.iter().any(|(name, _)| name == FONT_FAMILY),
            "bundled face is not {FONT_FAMILY}: {:?}",
            face.families
        );
    }
}

#[test]
fn text_is_laid_out_on_one_line() {
    let mut fs = font_system();
    let text_box = render_text_box(&mut fs, SPIKE_TEXT);
    assert_eq!(text_box.line_count, 1, "text must not wrap");

    // Bounding box of the dark (ink) pixels: one line is wide and no taller than the line height.
    let pixmap = &text_box.pixmap;
    let width = pixmap.width() as usize;
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (usize::MAX, 0, usize::MAX, 0);
    for (i, px) in pixmap.data().as_chunks::<4>().0.iter().enumerate() {
        if px[0] < 128 {
            let (x, y) = (i % width, i / width);
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
    }
    assert!(max_x > min_x, "no ink rendered");
    let ink_width = max_x - min_x;
    let ink_height = max_y - min_y;
    assert!(ink_width > 60, "ink is {ink_width}px wide; the text is clipped or wrapped");
    assert!(ink_height <= 22, "ink is {ink_height}px tall; the text spans several lines");
}
