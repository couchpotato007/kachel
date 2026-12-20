//! Tests of the uniform words of dynamic components (ADR 0050, point 2 and 3): interning a type from a constructor and
//! the `TypeInfo`s of its arguments, and boxing a value into one word and unboxing it again.

use kachel_sema::Ty;

use crate::uniform::{box_words, type_info_applied, unbox_words};
use crate::{live_objects, type_info, Owned};

fn str_info() -> &'static crate::TypeInfo {
    type_info(&Ty::Str)
}

#[test]
fn a_constructor_applied_to_argument_infos_is_the_interned_info_of_the_concrete_type() {
    // `(a, int)` with `a` = string is `(string, int)`: two words, the first a pointer.
    let ctor = Ty::Tuple(vec![Ty::Var(7), Ty::Int]);
    let applied = type_info_applied(&ctor, &[7], &[str_info()]);
    assert_eq!(applied.ty(), &Ty::Tuple(vec![Ty::Str, Ty::Int]));
    assert_eq!(applied.layout().ptrs(), &[true, false]);
    let again = type_info_applied(&ctor, &[7], &[str_info()]);
    assert!(std::ptr::eq(applied, again), "the same type gives the same info");
    let other = type_info_applied(&ctor, &[7], &[type_info(&Ty::Int)]);
    assert!(!std::ptr::eq(applied, other), "a different type gives another info");
}

#[test]
fn a_one_word_value_is_its_own_uniform_word() {
    let info = type_info(&Ty::Int);
    assert_eq!(box_words(info, &[42]), 42);
    assert_eq!(unbox_words(info, 42), vec![42]);
}

#[test]
fn a_unit_value_is_word_zero_and_unboxes_to_no_words() {
    let info = type_info(&Ty::Unit);
    assert_eq!(box_words(info, &[]), 0);
    assert_eq!(unbox_words(info, 0), Vec::<u64>::new());
}

#[test]
fn a_two_word_value_is_boxed_and_unboxed_to_its_words() {
    let info = type_info(&Ty::Tuple(vec![Ty::Int, Ty::Int]));
    let start = live_objects();
    let word = box_words(info, &[1, 2]);
    assert_ne!(word, 1, "a two-word value is a pointer, not its first word");
    assert_eq!(live_objects(), start + 1, "one boxed object");
    let words = unbox_words(info, word);
    assert_eq!(words, vec![1, 2]);
    assert_eq!(live_objects(), start, "the box is released by unboxing");
}

#[test]
fn a_boxed_value_keeps_its_references_until_it_is_dropped() {
    // `(string, int, string)` has three words: boxed. Unboxing hands its two strings to the caller, who drops them.
    let info = type_info(&Ty::Tuple(vec![Ty::Str, Ty::Int, Ty::Str]));
    let start = live_objects();
    let first = crate::heap::str_new("a");
    let second = crate::heap::str_new("b");
    let word = box_words(info, &[first, 5, second]);
    assert_eq!(live_objects(), start + 3, "two strings and the box");
    let owned = Owned::new(unbox_words(info, word), info);
    assert_eq!(live_objects(), start + 2, "the strings are held by the unboxed value");
    drop(owned);
    assert_eq!(live_objects(), start, "dropping the value frees everything");
}
