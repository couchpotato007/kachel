//! The `std/color` natives (ADR 0092). A `Color` is one word: its bytes red, green, blue and alpha, the lowest first. Mixing
//! and lightness work in OKLab, where equal steps look equal. None of them panics: what is out of range is clamped.

use kachel_std::ColorOp;

use crate::heap::str_get;
use crate::natives::put_words;
use crate::typeinfo::TypeInfo;
use crate::{NativeFn, RtCtx, OK};

/// The native of a `std/color` operation.
pub fn color_fn(op: ColorOp) -> NativeFn {
    match op {
        ColorOp::Mix => mix,
        ColorOp::Opacity => opacity,
        ColorOp::Lighter => lighter,
        ColorOp::Darker => darker,
        ColorOp::Parse => parse,
    }
}

type Rgba = [u8; 4];
type Lab = [f64; 3];

fn color(word: u64) -> Rgba {
    (word as u32).to_le_bytes()
}

fn word(color: Rgba) -> u64 {
    u64::from(u32::from_le_bytes(color))
}

/// `x` in the range 0 to 1, and 0 for a NaN.
fn unit(x: f64) -> f64 {
    if x.is_nan() {
        0.0
    } else {
        x.clamp(0.0, 1.0)
    }
}

fn byte(x: f64) -> u8 {
    (unit(x) * 255.0).round() as u8
}

fn to_linear(channel: u8) -> f64 {
    let c = f64::from(channel) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn from_linear(c: f64) -> f64 {
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn to_lab([r, g, b, _]: Rgba) -> Lab {
    let (r, g, b) = (to_linear(r), to_linear(g), to_linear(b));
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    [
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    ]
}

/// The linear red, green and blue of a color; they are out of 0 to 1 when the screen cannot show it.
fn to_rgb([l, a, b]: Lab) -> [f64; 3] {
    let x = (l + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let y = (l - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let z = (l - 0.0894841775 * a - 1.2914855480 * b).powi(3);
    [
        4.0767416621 * x - 3.3077115913 * y + 0.2309699292 * z,
        -1.2684380046 * x + 2.6097574011 * y - 0.3413193965 * z,
        -0.0041960863 * x - 0.7034186147 * y + 1.7076147010 * z,
    ]
}

/// The color `lab` with `alpha`. One the screen cannot show loses color, not lightness, until it can be shown.
fn shown(lab: Lab, alpha: u8) -> Rgba {
    let faded = |keep: f64| to_rgb([lab[0], lab[1] * keep, lab[2] * keep]);
    let fits = |rgb: [f64; 3]| rgb.iter().all(|c| (-1e-4..=1.0001).contains(c));
    let mut rgb = faded(1.0);
    if !fits(rgb) {
        let (mut low, mut high) = (0.0, 1.0);
        for _ in 0..24 {
            let middle = (low + high) / 2.0;
            if fits(faded(middle)) {
                low = middle;
            } else {
                high = middle;
            }
        }
        rgb = faded(low);
    }
    let [r, g, b] = rgb.map(|c| byte(from_linear(c)));
    [r, g, b, alpha]
}

/// The color `t` of the way from `a` to `b`. Each side counts by its opacity, so a transparent color gives no tint.
fn mixed(a: Rgba, b: Rgba, t: f64) -> Rgba {
    let t = unit(t);
    if t == 0.0 || a == b {
        return a;
    }
    if t == 1.0 {
        return b;
    }
    let (from, to) = (f64::from(a[3]) / 255.0 * (1.0 - t), f64::from(b[3]) / 255.0 * t);
    let alpha = from + to;
    if alpha == 0.0 {
        return if t < 0.5 { a } else { b };
    }
    let (x, y) = (to_lab(a), to_lab(b));
    shown(std::array::from_fn(|i| (x[i] * from + y[i] * to) / alpha), byte(alpha))
}

/// `c` with its perceived lightness (0 for black, 1 for white) moved by `step`.
fn moved(c: Rgba, step: f64) -> Rgba {
    if step == 0.0 || step.is_nan() {
        return c;
    }
    let [l, a, b] = to_lab(c);
    match unit(l + step) {
        0.0 => [0, 0, 0, c[3]],
        1.0 => [255, 255, 255, c[3]],
        l => shown([l, a, b], c[3]),
    }
}

/// The color that `#rrggbb` or `#rrggbbaa` spells.
fn parsed(text: &str) -> Option<Rgba> {
    let digits = text.strip_prefix('#')?;
    if !matches!(digits.len(), 6 | 8) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut color = [255; 4];
    for (i, channel) in color.iter_mut().enumerate().take(digits.len() / 2) {
        *channel = u8::from_str_radix(&digits[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(color)
}

/// `fn(Color, Color, float) -> Color`
unsafe extern "C" fn mix(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    *ret = word(mixed(color(*args), color(*args.add(1)), f64::from_bits(*args.add(2))));
    OK
}

/// `fn(Color, float) -> Color`
unsafe extern "C" fn opacity(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let [r, g, b, _] = color(*args);
    *ret = word([r, g, b, byte(f64::from_bits(*args.add(1)))]);
    OK
}

/// `fn(Color, float) -> Color`. A negative amount changes nothing.
unsafe extern "C" fn lighter(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    *ret = word(moved(color(*args), unit(f64::from_bits(*args.add(1)))));
    OK
}

/// `fn(Color, float) -> Color`. A negative amount changes nothing.
unsafe extern "C" fn darker(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    *ret = word(moved(color(*args), -unit(f64::from_bits(*args.add(1)))));
    OK
}

/// `fn(string) -> (bool, Color)`: whether the text is a color, and the color (transparent black if not).
unsafe extern "C" fn parse(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let parsed = parsed(str_get(*args));
    put_words(ret, &[u64::from(parsed.is_some()), word(parsed.unwrap_or([0; 4]))]);
    OK
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLORS: [Rgba; 7] = [
        [0, 0, 0, 255],
        [255, 255, 255, 255],
        [255, 0, 0, 255],
        [0, 0, 255, 128],
        [203, 166, 247, 255],
        [30, 30, 46, 0],
        [1, 254, 77, 9],
    ];

    #[test]
    fn a_color_survives_the_way_through_oklab() {
        for c in COLORS {
            assert_eq!(shown(to_lab(c), c[3]), c);
        }
    }

    #[test]
    fn the_ends_of_a_mix_are_exact_and_what_is_outside_is_clamped() {
        for a in COLORS {
            for b in COLORS {
                for (t, end) in [(0.0, a), (-3.0, a), (f64::NAN, a), (1.0, b), (9.0, b)] {
                    assert_eq!(mixed(a, b, t), end);
                }
            }
        }
    }

    #[test]
    fn a_transparent_color_gives_no_tint_to_a_mix() {
        assert_eq!(mixed([255, 0, 0, 255], [0, 0, 255, 0], 0.5), [255, 0, 0, 128]);
    }

    #[test]
    fn the_lightness_moves_by_the_step_and_the_opacity_stays() {
        for c in COLORS {
            for step in [-0.3, -0.05, 0.05, 0.3] {
                let after = moved(c, step);
                assert_eq!(after[3], c[3]);
                let expected = unit(to_lab(c)[0] + step);
                // Close to black one step of a channel is a large step of lightness (0.07 from black to #010101).
                let close = if expected < 0.2 { 0.07 } else { 0.01 };
                assert!((to_lab(after)[0] - expected).abs() < close, "{c:?} by {step}: {after:?}");
            }
            assert_eq!(moved(c, 1.0), [255, 255, 255, c[3]]);
            assert_eq!(moved(c, -1.0), [0, 0, 0, c[3]]);
        }
    }

    #[test]
    fn only_the_two_forms_are_colors() {
        assert_eq!(parsed("#cba6f7"), Some([203, 166, 247, 255]));
        assert_eq!(parsed("#CBA6F780"), Some([203, 166, 247, 128]));
        for text in
            ["", "#", "cba6f7", "#fff", "#cba6f", "#cba6f70", "#cba6f7801", "#gba6f7", " #cba6f7", "#+1+1+1", "#ää1"]
        {
            assert_eq!(parsed(text), None, "{text}");
        }
    }
}
