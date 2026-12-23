//! Every form of a Kachel shader function on the GPU (ADR 0083, M8-08) is drawn in its box of
//! `tests/golden/render/kachel_shader_forms`, and the same function run on the CPU (the `test` of that program) gives
//! the same colour at three pixels of the box, within 2 of 255. A form without a box in the grid is a gap.
//! The rendering needs the software Vulkan driver of the devshell (`KACHEL_LAVAPIPE_ICD`), as the golden cases do.

use std::path::{Path, PathBuf};
use std::process::Command;

const CASE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/render/kachel_shader_forms");

/// The forms of the grid, in the order of its boxes: box `k` is at column `k % 6` and row `k / 6` of 48 pixels, from
/// (8, 8), and is 40 by 40.
const FORMS: [&str; 21] = [
    "f0_helper",
    "f1_other_package",
    "f2_generic_float",
    "f3_generic_vec3",
    "f4_var",
    "f5_while",
    "f6_for",
    "f7_break_continue",
    "f8_early_return",
    "f9_nested",
    "f10_match_guard",
    "f11_record",
    "f12_tuple",
    "f13_enum",
    "f14_noise",
    "f15_negative_div_rem",
    "f16_round_half",
    "f17_record_equal",
    "f18_pow_negative",
    "f19_pow_zero",
    "f20_not_a_number",
];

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
fn every_form_of_a_shader_draws_what_the_cpu_computes() {
    let icd =
        std::env::var("KACHEL_LAVAPIPE_ICD").expect("KACHEL_LAVAPIPE_ICD is not set: run the suite in the devshell");
    let picture = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("shader-forms.png");
    let status = Command::new(env!("CARGO_BIN_EXE_kachel"))
        .current_dir(CASE)
        .env("VK_ICD_FILENAMES", icd)
        .args(["render", "main.kl", "--component", "Grid", "--size", "300x198", "--out"])
        .arg(&picture)
        .status()
        .expect("kachel starts");
    assert!(status.success(), "rendering the grid failed");
    let (width, _height, pixels) = decode(&picture);

    let out = Command::new(env!("CARGO_BIN_EXE_kachel"))
        .current_dir(CASE)
        .args(["test", "--json", "main.kl"])
        .output()
        .expect("kachel starts");
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).expect("the test report is JSON");
    assert_eq!(report["failed"], 0, "the test passes: {report}");
    let printed = report["tests"][0]["output"].as_str().expect("the output of the test");

    let mut worst = vec![0i32; FORMS.len()];
    let mut lines = 0;
    for line in printed.lines() {
        let v: Vec<f64> = line.split(' ').map(|x| x.parse().expect("a number")).collect();
        let (k, sx, sy) = (v[0] as usize, v[1], v[2]);
        let x = 8 + (k % 6) * 48 + sx as usize;
        let y = 8 + (k / 6) * 48 + sy as usize;
        let index = (y * width as usize + x) * 4;
        for channel in 0..3 {
            let gpu = i32::from(pixels[index + channel]);
            let cpu = v[3 + channel] as i32;
            worst[k] = worst[k].max((gpu - cpu).abs());
            assert!(
                (gpu - cpu).abs() <= 2,
                "{} at ({sx}, {sy}), channel {channel}: the GPU draws {gpu}, the CPU computes {cpu}",
                FORMS[k]
            );
        }
        lines += 1;
    }
    assert_eq!(lines, FORMS.len() * 3, "three pixels of each form are printed: {printed}");
    for (form, diff) in FORMS.iter().zip(&worst) {
        eprintln!("{form}: the largest difference between the GPU and the CPU is {diff} of 255");
    }
}
