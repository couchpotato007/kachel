//! Builders of record and variant values from their labelled fields and tags (ADR 0036, "Services (M3-06)"). The natives
//! that build values from outside data (niri, JSON, regex, processes, time) use these, so the layout rules live in one
//! place. The builders take over the references the words hold: every pointer word given is owned by the result.

use kachel_sema::Ty;

use crate::heap::{boxed_new, variant_new, Part};
use crate::layout::Layout;
use crate::typeinfo::{enum_variants, type_info, Installed, TypeInfo};

/// The value of the closed record type of `info` from its fields, given by label in any order. The result holds the
/// words of the record in label order, as one boxed pointer when the record is boxed (more than four words).
///
/// Panics when a given label is not a field of the type, when a field is missing, or when a field has the wrong number
/// of words: those are bugs of the caller.
pub fn record(info: &TypeInfo, fields: Vec<(&str, Vec<u64>)>) -> Vec<u64> {
    let Ty::Record(types, None) = unalias(info.ty()) else {
        panic!("kachel-rt: record is given a type that is not a closed record")
    };
    for (label, _) in &fields {
        assert!(types.iter().any(|(name, _)| name == label), "kachel-rt: the record has no field `{label}`");
    }
    let mut parts: Vec<Part> = Vec::with_capacity(types.len());
    let mut words: Vec<u64> = Vec::new();
    for (name, ty) in types {
        let (_, field_words) = fields
            .iter()
            .find(|(label, _)| label == name)
            .unwrap_or_else(|| panic!("kachel-rt: the record field `{name}` is missing"));
        let field = type_info(ty);
        assert_eq!(field_words.len(), field.layout().words(), "kachel-rt: field `{name}` has the wrong words");
        parts.push((ty.clone(), field.layout().ptrs().to_vec()));
        words.extend_from_slice(field_words);
    }
    if Layout::is_boxed_aggregate(info.ty(), &Installed) {
        vec![boxed_new(parts, &words)]
    } else {
        words
    }
}

/// The value of the enum type of `info` for the variant with tag `tag`, with the payload `payload` (its parts) whose
/// words are `words`. An enum without a payload variant is its tag; otherwise it is one pointer to the variant object,
/// fieldless variants included.
///
/// Panics when `info` is not an enum, or when the payload does not match the words.
pub fn variant(info: &TypeInfo, tag: u64, payload: Vec<Part>, words: &[u64]) -> Vec<u64> {
    assert!(matches!(unalias(info.ty()), Ty::Enum { .. }), "kachel-rt: variant is given a type that is not an enum");
    match info.layout().ptrs() {
        [false] => {
            assert!(payload.is_empty() && words.is_empty(), "kachel-rt: an enum without payloads has no payload");
            vec![tag]
        }
        [true] => vec![variant_new(payload, tag, words)],
        _ => panic!("kachel-rt: an enum has the layout of one word"),
    }
}

/// The tag of the variant named `name` in the enum type of `info` (its position in the installed declaration).
///
/// Panics when `info` is not an enum, the enum is not installed, or it has no such variant: those are bugs.
pub fn tag_of(info: &TypeInfo, name: &str) -> u64 {
    let Ty::Enum { id, .. } = unalias(info.ty()) else {
        panic!("kachel-rt: tag_of is given a type that is not an enum")
    };
    let variants = enum_variants(*id).unwrap_or_else(|| panic!("kachel-rt: the enum {id} is not installed"));
    variants
        .iter()
        .position(|(variant, _)| variant == name)
        .unwrap_or_else(|| panic!("kachel-rt: the enum has no variant `{name}`")) as u64
}

fn unalias(ty: &Ty) -> &Ty {
    match ty {
        Ty::Alias { ty, .. } => unalias(ty),
        other => other,
    }
}
