//! The `kachel/material` natives (ADR 0092): the Material 3 roles of a color, for light and for dark. The colors are those of the
//! crate `material-colors`, a port of Google's library, with the 2021 version of the color specification.

use kachel_sema::Ty;
use kachel_std::MaterialOp;
use material_colors::color::Rgb;
use material_colors::dynamic_color::{DynamicScheme, Platform, SpecVersion, Variant};
use material_colors::hct::Hct;
use material_colors::quantize::{Quantizer, QuantizerCelebi};
use material_colors::scheme::Scheme;
use material_colors::score::Score;

use crate::heap::boxed_new;
use crate::natives::put_words;
use crate::typeinfo::TypeInfo;
use crate::{NativeFn, RtCtx, OK};

/// The native of a `kachel/material` operation.
pub fn material_fn(op: MaterialOp) -> NativeFn {
    match op {
        MaterialOp::Scheme => scheme,
    }
}

/// The number of roles of a scheme.
const ROLES: usize = 49;

/// The style of a tag of the enum `Style`, in declaration order.
fn variant(tag: u64) -> Variant {
    match tag {
        0 => Variant::TonalSpot,
        1 => Variant::Vibrant,
        2 => Variant::Content,
        _ => Variant::Monochrome,
    }
}

/// The roles of the color `source` in a style, sorted by their names as the fields of a record are.
fn roles(source: Rgb, style: Variant, dark: bool) -> [Rgb; ROLES] {
    let source = Hct::new(source);
    let scheme = DynamicScheme::from_spec(source, style, dark, Some(0.0), Platform::Phone, SpecVersion::Spec2021);
    let s = Scheme::from(scheme);
    [
        s.background,
        s.error,
        s.error_container,
        s.inverse_on_surface,
        s.inverse_primary,
        s.inverse_surface,
        s.on_background,
        s.on_error,
        s.on_error_container,
        s.on_primary,
        s.on_primary_container,
        s.on_primary_fixed,
        s.on_primary_fixed_variant,
        s.on_secondary,
        s.on_secondary_container,
        s.on_secondary_fixed,
        s.on_secondary_fixed_variant,
        s.on_surface,
        s.on_surface_variant,
        s.on_tertiary,
        s.on_tertiary_container,
        s.on_tertiary_fixed,
        s.on_tertiary_fixed_variant,
        s.outline,
        s.outline_variant,
        s.primary,
        s.primary_container,
        s.primary_fixed,
        s.primary_fixed_dim,
        s.scrim,
        s.secondary,
        s.secondary_container,
        s.secondary_fixed,
        s.secondary_fixed_dim,
        s.shadow,
        s.surface,
        s.surface_bright,
        s.surface_container,
        s.surface_container_high,
        s.surface_container_highest,
        s.surface_container_low,
        s.surface_container_lowest,
        s.surface_dim,
        s.surface_tint,
        s.surface_variant,
        s.tertiary,
        s.tertiary_container,
        s.tertiary_fixed,
        s.tertiary_fixed_dim,
    ]
}

/// The words of a scheme: the records of its dark and of its light roles, sorted as its fields are. Each is a boxed record, as
/// it has more than four words.
fn words(color: u64, style: u64) -> [u64; 2] {
    let [red, green, blue, _] = (color as u32).to_le_bytes();
    [true, false].map(|dark| {
        let words = roles(Rgb::new(red, green, blue), variant(style), dark)
            .map(|c| u64::from(u32::from_le_bytes([c.red, c.green, c.blue, 0xff])));
        boxed_new(vec![(Ty::Color, vec![false]); ROLES], &words)
    })
}

/// `fn(Color, int) -> Scheme`: the scheme of a color in the style of the tag. The opacity of the color does not count.
unsafe extern "C" fn scheme(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    put_words(ret, &words(*args, *args.add(1)));
    OK
}

/// The number of colors a picture is reduced to before one is chosen, as Google's library does.
const CLUSTERS: usize = 128;

/// The color of a picture that its scheme is made from: a frequent and colorful one. None when no color of the picture
/// is colorful enough, as in a gray one. `pixels` are RGBA; those that are not opaque do not count.
pub fn color_of_picture(pixels: &[u8]) -> Option<[u8; 3]> {
    let opaque: Vec<Rgb> = pixels.chunks_exact(4).filter(|p| p[3] == 255).map(|p| Rgb::new(p[0], p[1], p[2])).collect();
    if opaque.is_empty() {
        return None;
    }
    // Black has no chroma, so it is never chosen: it stands for no color.
    let none = Rgb::new(0, 0, 0);
    let clusters = QuantizerCelebi::quantize(&opaque, CLUSTERS).color_to_count;
    let chosen = Score::score(&clusters, None, Some(none), None)[0];
    (chosen != none).then_some([chosen.red, chosen.green, chosen.blue])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The table that Google's library made (`reference/material.mjs`): seed, style and mode, then a color for each role.
    const REFERENCE: &str = include_str!("../../reference/material.tsv");

    #[test]
    fn the_roles_are_those_of_the_reference_implementation() {
        let mut lines = REFERENCE.lines().map(|line| line.split('\t').collect::<Vec<_>>());
        let names = lines.next().expect("the names of the roles").split_off(3);
        let mut sorted = names.clone();
        sorted.sort_unstable();
        let mut compared = 0;
        for line in lines {
            let (seed, style, dark) = (line[0], line[1], line[2] == "dark");
            let tag = ["TonalSpot", "Vibrant", "Content", "Monochrome"].iter().position(|name| *name == style);
            let style_of_tag = variant(tag.expect("a known style") as u64);
            let source = hex(seed);
            let ours = roles(Rgb::from_u32(source), style_of_tag, dark);
            for (name, theirs) in names.iter().zip(&line[3..]) {
                // For black the reference has a middle gray on the black container; the port has white, which reads better.
                let on_black = matches!(*name, "on_primary_container" | "on_tertiary_container");
                if on_black && (seed, style) == ("#000000", "Content") {
                    continue;
                }
                let c = ours[sorted.binary_search(name).expect("a role")];
                let ours = format!("#{:02x}{:02x}{:02x}", c.red, c.green, c.blue);
                assert_eq!(ours, *theirs, "{name} of {seed}, {style}, dark: {dark}");
                compared += 1;
            }
        }
        assert_eq!(compared, 9 * 4 * 2 * ROLES - 4);
    }

    /// The colors that Google's library chose (`reference/pictures.mjs`) for the pictures of `picture`.
    const CHOSEN: &str = include_str!("../../reference/pictures.tsv");

    /// A made-up picture of 96 x 96 pixels, of integers alone, as in `reference/pictures.mjs`.
    fn picture(kind: &str) -> Vec<u8> {
        let mut seed: u64 = 7;
        let mut n = |k: u64| {
            seed = (seed * 1_103_515 + 12_345) % 2_147_483_647;
            (seed >> 8) % k
        };
        let mut pixels = Vec::new();
        for y in 0..96u64 {
            for x in 0..96u64 {
                let color = match kind {
                    "sky" => [40 + (y >> 1) + n(12), 90 + (y >> 1) + n(12), 190 - (y >> 2) + n(12)],
                    "meadow" if y < 40 => [120 + n(20), 170 + n(20), 220 + n(20)],
                    "meadow" => [50 + n(40), 120 + n(50), 30 + n(30)],
                    "patches" => [[200, 40, 50], [40, 60, 180], [240, 200, 60], [90, 90, 90]]
                        [(((x >> 4) + (y >> 4)) & 3) as usize]
                        .map(|c| c + n(10)),
                    "accent" if x > 80 && y > 80 => [230 + n(20), 60 + n(20), 120 + n(20)],
                    "accent" => [40 + n(8); 3],
                    "noise" => [n(256), n(256), n(256)],
                    "flat" => [103, 80, 164],
                    other => panic!("no picture {other}"),
                };
                pixels.extend(color.map(|c| c as u8));
                pixels.push(255);
            }
        }
        pixels
    }

    /// Google's library starts from random clusters and gives a slightly different color each time; ours always starts
    /// alike.
    #[test]
    fn the_color_of_a_picture_agrees_with_the_reference() {
        let mut compared = 0;
        for line in CHOSEN.lines() {
            let (kind, theirs) = line.split_once('\t').expect("a picture and its color");
            let [r, g, b] = color_of_picture(&picture(kind)).expect("a usable color");
            let (ours, theirs) = (Hct::new(Rgb::new(r, g, b)), Hct::new(Rgb::from_u32(hex(theirs))));
            let hue = (ours.get_hue() - theirs.get_hue()).abs();
            let off =
                [hue.min(360.0 - hue), ours.get_chroma() - theirs.get_chroma(), ours.get_tone() - theirs.get_tone()];
            assert!(off.iter().all(|d| d.abs() < 5.0), "{kind}: #{r:02x}{g:02x}{b:02x}, off by {off:?}");
            assert_eq!(color_of_picture(&picture(kind)), Some([r, g, b]), "the same picture, the same color");
            compared += 1;
        }
        assert_eq!(compared, 6);
    }

    fn hex(color: &str) -> u32 {
        u32::from_str_radix(&color[1..], 16).expect("a color")
    }

    #[test]
    fn a_picture_without_a_usable_color_has_none() {
        assert_eq!(color_of_picture(&[]), None);
        assert_eq!(color_of_picture(&[200, 30, 30, 128]), None, "pixels that are not opaque do not count");
        let gray: Vec<u8> = (0..=255).flat_map(|v| [v, v, v, 255]).collect();
        assert_eq!(color_of_picture(&gray), None);
    }
}
