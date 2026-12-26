//! Layout table (ADR 0036, "Layout details (M3-04)"): the words of each type and which of them are heap pointers.

use crate::{Decls, Layout, UNBOXED_WORDS};
use kachel_sema::Ty;

/// Enums of the test program: the ids of the enums that have a variant with payload.
struct TestDecls {
    with_payload: Vec<usize>,
}

impl Decls for TestDecls {
    fn has_payload(&self, enum_id: usize) -> bool {
        self.with_payload.contains(&enum_id)
    }
}

const PLAIN_ENUM: usize = 1;
const PAYLOAD_ENUM: usize = 2;

fn decls() -> TestDecls {
    TestDecls { with_payload: vec![PAYLOAD_ENUM] }
}

fn ptrs(ty: &Ty) -> Vec<bool> {
    Layout::of(ty, &decls()).ptrs().to_vec()
}

fn enum_ty(id: usize) -> Ty {
    Ty::Enum { id, name: format!("E{id}"), args: vec![] }
}

fn record(fields: &[(&str, Ty)]) -> Ty {
    Ty::Record(fields.iter().map(|(l, t)| (l.to_string(), t.clone())).collect(), None)
}

#[test]
fn scalars_are_one_unboxed_word() {
    for ty in [Ty::Int, Ty::Float, Ty::Length, Ty::Duration, Ty::Time, Ty::Bool, Ty::Color, Ty::Signal] {
        assert_eq!(ptrs(&ty), vec![false], "{ty}");
    }
}

#[test]
fn unit_has_no_words() {
    assert_eq!(ptrs(&Ty::Unit), Vec::<bool>::new());
}

#[test]
fn range_is_two_unboxed_words() {
    assert_eq!(ptrs(&Ty::Range), vec![false, false]);
}

#[test]
fn heap_types_are_one_pointer_word() {
    let array = Ty::Array(Box::new(Ty::Int));
    let map = Ty::Map(Box::new(Ty::Str), Box::new(Ty::Int));
    let func = Ty::Fn(vec![Ty::Int], Box::new(Ty::Int));
    for ty in [Ty::Str, array, map, Ty::Regex, Ty::Bytes, func] {
        assert_eq!(ptrs(&ty), vec![true], "{ty}");
    }
}

#[test]
fn enum_without_payload_is_an_unboxed_tag() {
    assert_eq!(ptrs(&enum_ty(PLAIN_ENUM)), vec![false]);
}

#[test]
fn enum_with_some_payload_is_a_pointer() {
    assert_eq!(ptrs(&enum_ty(PAYLOAD_ENUM)), vec![true]);
}

#[test]
fn small_tuple_is_unboxed_and_flattened_in_order() {
    let t = Ty::Tuple(vec![Ty::Int, Ty::Str, Ty::Bool]);
    assert_eq!(ptrs(&t), vec![false, true, false]);
}

#[test]
fn tuple_of_four_words_is_still_unboxed() {
    let t = Ty::Tuple(vec![Ty::Int, Ty::Int, Ty::Int, Ty::Int]);
    assert_eq!(UNBOXED_WORDS, 4);
    assert_eq!(ptrs(&t), vec![false; 4]);
}

#[test]
fn tuple_of_five_words_is_one_boxed_pointer() {
    let t = Ty::Tuple(vec![Ty::Int, Ty::Int, Ty::Int, Ty::Int, Ty::Int]);
    assert_eq!(ptrs(&t), vec![true]);
}

#[test]
fn nested_small_tuples_are_flattened() {
    let t = Ty::Tuple(vec![Ty::Tuple(vec![Ty::Int, Ty::Str]), Ty::Bool]);
    assert_eq!(ptrs(&t), vec![false, true, false]);
}

#[test]
fn big_tuple_nested_in_a_small_one_counts_as_one_word() {
    let big = Ty::Tuple(vec![Ty::Int; 5]);
    let outer = Ty::Tuple(vec![big, Ty::Int]);
    assert_eq!(ptrs(&outer), vec![true, false]);
}

#[test]
fn small_record_is_unboxed_in_label_order() {
    let r = record(&[("a", Ty::Int), ("b", Ty::Str)]);
    assert_eq!(ptrs(&r), vec![false, true]);
}

#[test]
fn big_record_is_one_boxed_pointer() {
    let r = record(&[("a", Ty::Int), ("b", Ty::Int), ("c", Ty::Int), ("d", Ty::Int), ("e", Ty::Str)]);
    assert_eq!(ptrs(&r), vec![true]);
}

#[test]
fn alias_has_the_layout_of_what_it_stands_for() {
    let alias = Ty::Alias { name: "Pair".into(), args: vec![], ty: Box::new(Ty::Tuple(vec![Ty::Int, Ty::Str])) };
    assert_eq!(ptrs(&alias), vec![false, true]);
}

#[test]
fn an_enum_in_a_tuple_keeps_its_own_pointer_word() {
    let t = Ty::Tuple(vec![enum_ty(PAYLOAD_ENUM), enum_ty(PLAIN_ENUM)]);
    assert_eq!(ptrs(&t), vec![true, false]);
}

#[test]
#[should_panic(expected = "type variable")]
fn a_type_variable_has_no_layout() {
    let _ = ptrs(&Ty::Var(0));
}
