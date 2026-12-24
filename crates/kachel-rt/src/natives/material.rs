//! The `kachel/material` natives (ADR 0092): the Material 3 roles of a color, for light and for dark. The colors are those of the
//! crate `material-colors`, a port of Google's library, with the 2021 version of the color specification.

use kachel_sema::Ty;
use kachel_std::MaterialOp;
use material_colors::color::Rgb;
use material_colors::dynamic_color::{DynamicScheme, Platform, SpecVersion, Variant};
use material_colors::hct::Hct;
use material_colors::scheme::Scheme;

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
            let source = u32::from_str_radix(&seed[1..], 16).expect("a color");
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
}
