//! A Kachel function as a paint (ADR 0083, M8-07) is drawn as the same shader written as a WGSL file: the two pictures of
//! `tests/golden/render/kachel_shaders` (the components `Kachel` and `File`) differ by at most one step of 255 per channel.
//! The rendering needs the software Vulkan driver of the devshell (`KACHEL_LAVAPIPE_ICD`), as the golden cases do.

use std::path::{Path, PathBuf};
use std::process::Command;

const CASE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/render/kachel_shaders");

/// Renders one component of the case to `out`, with the driver the golden cases use.
fn render(component: &str, out: &Path) {
    let icd =
        std::env::var("KACHEL_LAVAPIPE_ICD").expect("KACHEL_LAVAPIPE_ICD is not set: run the suite in the devshell");
    let status = Command::new(env!("CARGO_BIN_EXE_kachel"))
        .current_dir(CASE)
        .env("VK_ICD_FILENAMES", icd)
        .args(["render", "main.kl", "--component", component, "--size", "260x140", "--out"])
        .arg(out)
        .status()
        .expect("kachel starts");
    assert!(status.success(), "rendering `{component}` failed");
}

/// The width, the height and the RGBA bytes of a PNG.
fn decode(path: &Path) -> (u32, u32, Vec<u8>) {
    let file = std::io::BufReader::new(std::fs::File::open(path).expect("the picture was written"));
    let mut reader = png::Decoder::new(file).read_info().expect("a PNG");
    let mut buf = vec![0; reader.output_buffer_size().expect("the buffer size")];
    let info = reader.next_frame(&mut buf).expect("the pixels");
    assert_eq!(info.color_type, png::ColorType::Rgba, "the picture is RGBA");
    buf.truncate(info.buffer_size());
    (info.width, info.height, buf)
}

#[test]
fn a_kachel_shader_draws_the_same_picture_as_its_wgsl_file() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let kachel = dir.join("shader-function-kachel.png");
    let file = dir.join("shader-function-file.png");
    render("Kachel", &kachel);
    render("File", &file);
    let (w1, h1, a) = decode(&kachel);
    let (w2, h2, b) = decode(&file);
    assert_eq!((w1, h1), (w2, h2), "the two pictures have the same size");
    assert!(a.chunks(4).any(|p| p[3] != 0), "the Kachel shader is drawn: the picture is not empty");
    let worst = a.iter().zip(&b).map(|(x, y)| (i32::from(*x) - i32::from(*y)).abs()).max().unwrap_or(0);
    eprintln!("the largest difference of a channel between the Kachel shader and the WGSL file: {worst} of 255");
    assert!(worst <= 1, "the Kachel shader and the WGSL file differ by {worst} steps of 255 in a channel");
}

/// The `kachel test` program that computes three pixels of the picture, with the same shader.
const PIXEL_TEST: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/test/shader_pixels");

#[test]
fn a_kachel_test_of_the_shader_matches_the_picture_at_three_pixels() {
    // The test prints the shader's colour over the fill at three pixels; the picture has the same pixels, within 2.
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let kachel = dir.join("shader-function-kachel.png");
    render("Kachel", &kachel);
    let (width, _height, pixels) = decode(&kachel);
    let out = Command::new(env!("CARGO_BIN_EXE_kachel"))
        .current_dir(PIXEL_TEST)
        .args(["test", "--json", "main.kl"])
        .output()
        .expect("kachel starts");
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).expect("the test report is JSON");
    assert_eq!(report["failed"], 0, "the test passes: {report}");
    let printed = report["tests"][0]["output"].as_str().expect("the output of the test");
    let lines: Vec<&str> = printed.lines().collect();
    assert_eq!(lines.len(), 3, "three pixels are printed: {printed}");
    for line in lines {
        let values: Vec<f64> = line.split(' ').map(|v| v.parse().expect("a number")).collect();
        let (x, y) = (values[0] as usize, values[1] as usize);
        let index = (y * width as usize + x) * 4;
        for channel in 0..3 {
            let picture = f64::from(pixels[index + channel]);
            let test = values[2 + channel];
            assert!(
                (picture - test).abs() <= 2.0,
                "pixel ({x}, {y}) channel {channel}: the picture has {picture}, the test {test}"
            );
        }
    }
}

/// The case of the Kachel effect beside its WGSL twin: `Pair` shows the two, and the margin of each is
/// drawn with it.
const EFFECT_CASE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/render/kachel_effect");

/// The area of the picture with the margin of an effect: the box, 96 by 48 logical pixels at (`x`, 24), grown by its
/// margin of 12 px on each side. The pictures are 280 by 240 pixels at a scale of 1.
fn margin_area(x: usize) -> std::ops::Range<usize> {
    x - 12..x + 96 + 12
}

#[test]
fn a_kachel_effect_with_margin_draws_the_same_area_as_its_wgsl_twin() {
    let icd =
        std::env::var("KACHEL_LAVAPIPE_ICD").expect("KACHEL_LAVAPIPE_ICD is not set: run the suite in the devshell");
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("effect-pair.png");
    let status = Command::new(env!("CARGO_BIN_EXE_kachel"))
        .current_dir(EFFECT_CASE)
        .env("VK_ICD_FILENAMES", icd)
        .args(["render", "main.kl", "--component", "Pair", "--size", "280x240", "--out"])
        .arg(&out)
        .status()
        .expect("kachel starts");
    assert!(status.success(), "rendering `Pair` failed");
    let (width, height, pixels) = decode(&out);
    assert_eq!((width, height), (280, 240), "the picture has the size of the case");
    let (kachel_x, file_x) = (24, 156);
    let mut worst = 0;
    let mut colours = std::collections::BTreeSet::new();
    for y in 12..84 {
        for (left, right) in margin_area(kachel_x).zip(margin_area(file_x)) {
            let a = (y * width as usize + left) * 4;
            let b = (y * width as usize + right) * 4;
            colours.insert([pixels[a], pixels[a + 1], pixels[a + 2], pixels[a + 3]]);
            for channel in 0..4 {
                worst = worst.max((i32::from(pixels[a + channel]) - i32::from(pixels[b + channel])).abs());
            }
        }
    }
    eprintln!("the largest difference of a channel between the Kachel effect and its WGSL twin: {worst} of 255");
    assert!(worst <= 1, "the Kachel effect and its WGSL twin differ by {worst} steps of 255 in a channel");
    assert!(colours.len() > 1, "the area is not one colour: {} colours", colours.len());
}
