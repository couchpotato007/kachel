//! The `std/json` encoder on the runtime layout (ADR 0036, "Services (M3-06)"). The mapping is ADR 0020: `Option` is `null`
//! or its item, `None` fields of a record are left out, other enums are externally tagged. A variant's payload types are
//! read from its object (the enums of the program have no payload types of their own).

use kachel_sema::Ty;
use kachel_std::JsonOp;
use serde_json::{Map, Number, Value as Json};

use crate::heap::{
    array_len, array_words, boxed_words, descriptor_of, map_entries, str_get, str_new, variant_payload, variant_tag,
};
use crate::layout::Layout;
use crate::natives::put_words;
use crate::typeinfo::{enum_variants, is_option, type_info, Installed, TypeInfo};
use crate::{NativeFn, RtCtx, OK};

/// The native of a `std/json` operation. `decode` is lowered with the type its call expects and is not a native.
pub fn json_fn(op: JsonOp) -> Option<NativeFn> {
    match op {
        JsonOp::Encode => Some(encode_native),
        JsonOp::Decode => None,
    }
}

/// The compact JSON text of the words `words` of a value of type `ty`.
pub fn encode(ty: &Ty, words: &[u64]) -> String {
    serde_json::to_string(&to_json(ty, words)).expect("a JSON value always prints")
}

/// `forall a. fn(a) -> string`: the JSON text of the argument, whose type is the first type argument.
unsafe extern "C" fn encode_native(
    _ctx: *mut RtCtx,
    tys: *const &'static TypeInfo,
    args: *const u64,
    ret: *mut u64,
) -> u32 {
    let value: &TypeInfo = *tys;
    let text = encode(value.ty(), std::slice::from_raw_parts(args, value.layout().words()));
    put_words(ret, &[str_new(&text)]);
    OK
}

/// The JSON value of the words `words` of a value of type `ty`.
pub fn to_json(ty: &Ty, words: &[u64]) -> Json {
    match unalias(ty) {
        Ty::Int | Ty::Duration | Ty::Time => Json::Number((words[0] as i64).into()),
        Ty::Float | Ty::Length => Number::from_f64(f64::from_bits(words[0])).map_or(Json::Null, Json::Number),
        Ty::Color => {
            let [r, g, b, a] = (words[0] as u32).to_le_bytes();
            Json::String(format!("#{r:02x}{g:02x}{b:02x}{a:02x}"))
        }
        Ty::Bool => Json::Bool(words[0] != 0),
        // A vector is the array of its components, each a number (ADR 0084).
        Ty::Vec(n) => Json::Array(
            words[..usize::from(*n)]
                .iter()
                .map(|w| Number::from_f64(f64::from_bits(*w)).map_or(Json::Null, Json::Number))
                .collect(),
        ),
        Ty::Unit => Json::Null,
        // A `Bytes` has no JSON form: the scene shows its length (ADR 0106). `std/json` refuses it at check time.
        Ty::Bytes => {
            // SAFETY: a `Bytes` word of a value the caller holds is a live bytes object.
            let len = unsafe { crate::bytes_get(words[0]) }.len();
            Json::String(format!("bytes({len})"))
        }
        // SAFETY: a string word of a value the caller holds is a live string object.
        Ty::Str => Json::String(unsafe { str_get(words[0]) }.to_string()),
        Ty::Tuple(items) => {
            let parts = split(ty, items.iter().collect(), words);
            Json::Array(parts.into_iter().map(|(t, w)| to_json(t, w)).collect())
        }
        Ty::Record(fields, None) => {
            let mut map = Map::new();
            let tys: Vec<&Ty> = fields.iter().map(|(_, t)| t).collect();
            for ((label, field_ty), (_, field)) in fields.iter().zip(split(ty, tys, words)) {
                if !is_none(field_ty, field) {
                    map.insert(label.clone(), to_json(field_ty, field));
                }
            }
            Json::Object(map)
        }
        Ty::Array(item) => {
            // SAFETY: the array word of a value the caller holds is a live array object.
            let (len, all) = unsafe { (array_len(words[0]), array_words(words[0])) };
            let width = type_info(item).layout().words();
            Json::Array((0..len).map(|i| to_json(item, &all[i * width..(i + 1) * width])).collect())
        }
        Ty::Map(_, value_ty) => {
            // SAFETY: the map word of a value the caller holds is a live map object.
            let entries = unsafe { map_entries(words[0]) };
            let mut map = Map::new();
            for (key, value) in entries {
                // SAFETY: a map key of a `serde` type is a live string object.
                let text = unsafe { str_get(key[0]) };
                map.insert(text.to_string(), to_json(value_ty, value));
            }
            Json::Object(map)
        }
        Ty::Enum { .. } => enum_json(ty, words),
        other => panic!("internal error: {other:?} has no JSON encoding"),
    }
}

/// `Option` is `null` or its item; other enums are a variant name, or the name with the payload.
fn enum_json(ty: &Ty, words: &[u64]) -> Json {
    let Ty::Enum { id, .. } = ty else { unreachable!("enum_json is given an enum") };
    let variants = enum_variants(*id).expect("the enum of a value is installed");
    let (tag, parts): (usize, Vec<(&Ty, &[u64])>) = if type_info(ty).layout().ptrs() == [true] {
        // SAFETY: a pointer word of an enum with payloads is a live variant object.
        let (tag, payload, desc) =
            unsafe { (variant_tag(words[0]), variant_payload(words[0]), descriptor_of(words[0])) };
        (tag as usize, split_by(desc.parts().iter().collect(), desc.masks(), payload))
    } else {
        (words[0] as usize, Vec::new())
    };
    if is_option(*id) {
        return match parts.first() {
            Some((item, words)) => to_json(item, words),
            None => Json::Null,
        };
    }
    let variant = variants[tag].0.clone();
    match parts.len() {
        0 => Json::String(variant),
        1 => tagged(variant, to_json(parts[0].0, parts[0].1)),
        _ => tagged(variant, Json::Array(parts.iter().map(|(t, w)| to_json(t, w)).collect())),
    }
}

fn tagged(name: String, payload: Json) -> Json {
    let mut map = Map::new();
    map.insert(name, payload);
    Json::Object(map)
}

/// Whether the words are a `None` of an `Option` type: an absent record field when it is encoded.
fn is_none(ty: &Ty, words: &[u64]) -> bool {
    match unalias(ty) {
        Ty::Enum { id, .. } if is_option(*id) && type_info(ty).layout().ptrs() == [true] => {
            // SAFETY: the word of an option with a payload type is a live variant object.
            unsafe { variant_payload(words[0]) }.is_empty()
        }
        _ => false,
    }
}

/// The words of the items of a tuple or record of type `ty`, each with its type: one boxed object when the aggregate is
/// boxed, else its items' words in order.
fn split<'a>(ty: &Ty, tys: Vec<&'a Ty>, words: &'a [u64]) -> Vec<(&'a Ty, &'a [u64])> {
    let body: &'a [u64] = if Layout::is_boxed_aggregate(ty, &Installed) {
        // SAFETY: the one word of a boxed aggregate is a live boxed object.
        unsafe { boxed_words(words[0]) }
    } else {
        words
    };
    let mut at = 0;
    tys.into_iter()
        .map(|t| {
            let n = type_info(t).layout().words();
            let part = &body[at..at + n];
            at += n;
            (t, part)
        })
        .collect()
}

/// The payload words of a variant object: each part's words, given the parts' pointer masks.
fn split_by<'a>(tys: Vec<&'a Ty>, masks: &[Vec<bool>], words: &'a [u64]) -> Vec<(&'a Ty, &'a [u64])> {
    let mut at = 0;
    tys.into_iter()
        .zip(masks)
        .map(|(t, mask)| {
            let part = &words[at..at + mask.len()];
            at += mask.len();
            (t, part)
        })
        .collect()
}

/// The unaliased type `ty`.
fn unalias(ty: &Ty) -> &Ty {
    match ty {
        Ty::Alias { ty, .. } => unalias(ty),
        other => other,
    }
}
