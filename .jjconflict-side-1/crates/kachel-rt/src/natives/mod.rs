//! The natives of the standard library and of the built-ins, on the runtime layout (ADR 0036, "Natives (M3-05)"). Each is
//! an `extern "C"` function of the `NativeFn` convention. `native_fn` and `builtin_fn` give the one for an operation, or
//! `None` while the operation still runs on the interpreter's values.

mod array;
mod builtins;
mod color;
mod fuzzy;
pub mod json;
mod map;
pub mod material;
mod math;
pub mod re;
mod settings;
mod str;
pub mod time;

#[cfg(test)]
mod json_tests;
#[cfg(test)]
mod re_tests;
#[cfg(test)]
mod settings_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod time_tests;

use kachel_std::Native;

pub use builtins::builtin_fn;

use crate::heap::retain;
use crate::NativeFn;

/// The native of an intrinsic of the standard library, or `None` while it runs on the interpreter's values.
pub fn native_fn(native: Native) -> Option<NativeFn> {
    match native {
        Native::Float(op) => Some(math::float_fn(op)),
        Native::Math(op) => Some(math::math_fn(op)),
        Native::Str(op) => Some(str::str_fn(op)),
        Native::Color(op) => Some(color::color_fn(op)),
        Native::Material(op) => Some(material::material_fn(op)),
        Native::Array(op) => Some(array::array_fn(op)),
        Native::Map(op) => Some(map::map_fn(op)),
        Native::Re(op) => Some(re::re_fn(op)),
        Native::Fuzzy(op) => Some(fuzzy::fuzzy_fn(op)),
        Native::Json(op) => json::json_fn(op),
        Native::Time(op) => time::time_fn(op),
        Native::Settings(op) => Some(settings::settings_fn(op)),
        _ => None,
    }
}

/// Whether `start..end` is a range of indexes of a sequence of `len` elements (`slice` panics otherwise).
pub(crate) fn in_slice_range(start: i64, end: i64, len: usize) -> bool {
    start >= 0 && start <= end && (end as u64) <= len as u64
}

/// A copy of `words`, whose pointer words are given by `mask` (one entry per word of a value; the mask repeats for each
/// value of `words`). Each pointer word of the copy gets a reference of its own: the words it copies are borrowed.
///
/// # Safety
/// Each pointer word of `words` is a live object of the runtime.
pub(crate) unsafe fn copy_retained(words: &[u64], mask: &[bool]) -> Vec<u64> {
    words
        .iter()
        .enumerate()
        .map(|(i, &word)| {
            if mask[i % mask.len()] {
                retain(word);
            }
            word
        })
        .collect()
}

/// Writes `words` to the result room `ret`, which is as large as the words of the result.
///
/// # Safety
/// `ret` has room for `words.len()` words.
pub(crate) unsafe fn put_words(ret: *mut u64, words: &[u64]) {
    for (i, &word) in words.iter().enumerate() {
        *ret.add(i) = word;
    }
}
