//! Uniform words for dynamic components (ADR 0050, points 2 and 3). Inside a dynamic component a value whose type has a
//! type variable is one word: the value itself when its concrete layout is one word, a word of zero for a value without
//! words, and else a pointer to a boxed object that holds its words. The `TypeInfo` of the concrete type says which.
//!
//! The `TypeInfo` of such a type is built at run time, from the constructor of the type (with the variables it has) and
//! the `TypeInfo`s the component was given for those variables (`type_info_applied`).

use kachel_sema::Ty;

use crate::heap::{boxed_new, boxed_words, release};
use crate::owned::share_words;
use crate::subst::{self, Subst};
use crate::typeinfo::{type_info, TypeInfo};

/// The interned `TypeInfo` of `ctor` with each variable `params[i]` replaced by `args[i]`'s type. `ctor` is a type with
/// variables, such as `(a, int)`; the result is the concrete type, here `(string, int)` for `a` = `string`.
///
/// Panics when `params` and `args` differ in length, or when `ctor` has a variable that `params` does not name.
pub fn type_info_applied(ctor: &Ty, params: &[u32], args: &[&'static TypeInfo]) -> &'static TypeInfo {
    assert_eq!(params.len(), args.len(), "kachel-rt: a type constructor takes one info per variable");
    let s: Subst = params.iter().zip(args).map(|(p, arg)| (*p, arg.ty().clone())).collect();
    type_info(&subst::apply(ctor, &s))
}

/// The uniform word of the value of `info` whose words are `words`. It takes the references the words hold: a boxed
/// value owns them until it is unboxed (`unbox_words`).
pub fn box_words(info: &'static TypeInfo, words: &[u64]) -> u64 {
    assert_eq!(words.len(), info.layout().words(), "kachel-rt: the words do not match the layout of {}", info.ty());
    match words.len() {
        0 => 0,
        1 => words[0],
        _ => boxed_new(vec![(info.ty().clone(), info.layout().ptrs().to_vec())], words),
    }
}

/// The words of the value of `info` that the uniform word `word` holds, as `box_words` made it. The value takes the
/// references its words hold, and the box is released.
pub fn unbox_words(info: &'static TypeInfo, word: u64) -> Vec<u64> {
    match info.layout().words() {
        0 => Vec::new(),
        1 => vec![word],
        _ => {
            // SAFETY: `word` is the box `box_words` made for a value of `info`, and it is live until it is released below.
            let owned = share_words(unsafe { boxed_words(word) }, info);
            // SAFETY: the box is released once: the references its words held now belong to `owned`.
            unsafe { release(word) };
            owned.into_words()
        }
    }
}
