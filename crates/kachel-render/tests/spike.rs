//! Golden test for the rendering spike. Regenerate the golden with `UPDATE_GOLDEN=1 cargo test -p kachel-render`
//! (same mechanism as the CLI golden tests).

use std::path::Path;

use kachel_render::{font_system, render_spike_png, FONT_FAMILY};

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
    assert_eq!(
        render_spike_png().expect("first"),
        render_spike_png().expect("second")
    );
}

#[test]
fn font_database_holds_only_the_bundled_face() {
    let mut fs = font_system();
    let faces: Vec<_> = fs.db_mut().faces().collect();
    assert_eq!(
        faces.len(),
        1,
        "expected exactly the bundled face, found {}",
        faces.len()
    );
    assert!(
        faces[0]
            .families
            .iter()
            .any(|(name, _)| name == FONT_FAMILY),
        "bundled face is not {FONT_FAMILY}: {:?}",
        faces[0].families
    );
}
