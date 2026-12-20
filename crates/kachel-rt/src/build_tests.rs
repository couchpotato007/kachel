//! The record and variant builders (ADR 0036, "Services (M3-06)"): values built from labelled fields and tags, checked
//! against the layout of their type and released again.

use kachel_sema::Ty;

use crate::build::{record, tag_of, tuple, variant};
use crate::heap::{boxed_words, str_get, str_new, variant_payload, variant_tag};
use crate::typeinfo::{install_enums, type_info, EnumDecl};
use crate::{live_objects, Owned};

const PLAIN_ENUM: usize = 101;
const PAYLOAD_ENUM: usize = 102;

fn plain_enum() -> Ty {
    Ty::Enum { id: PLAIN_ENUM, name: "Plain".to_string(), args: Vec::new() }
}

fn payload_enum() -> Ty {
    Ty::Enum { id: PAYLOAD_ENUM, name: "Maybe".to_string(), args: Vec::new() }
}

fn install() {
    install_enums(&[
        EnumDecl { id: PLAIN_ENUM, variants: vec![("Off".to_string(), 0), ("On".to_string(), 0)] },
        EnumDecl { id: PAYLOAD_ENUM, variants: vec![("Nothing".to_string(), 0), ("Just".to_string(), 1)] },
    ]);
}

fn label(name: &str) -> String {
    name.to_string()
}

#[test]
fn small_record_is_unboxed_in_label_order() {
    install();
    let start = live_objects();
    {
        // The type lists the fields a, b; the caller gives them in the other order.
        let ty = Ty::Record(vec![(label("a"), Ty::Int), (label("b"), Ty::Int)], None);
        let info = type_info(&ty);
        let words = record(info, vec![("b", vec![2]), ("a", vec![1])]);
        assert_eq!(words, vec![1, 2]);
        let owned = Owned::new(words, info.layout().clone());
        assert_eq!(owned.words(), &[1, 2]);
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn record_fields_keep_their_pointer_words() {
    install();
    let start = live_objects();
    {
        // A record of an int and a string: two words, the second a heap pointer owned by the record.
        let ty = Ty::Record(vec![(label("n"), Ty::Int), (label("s"), Ty::Str)], None);
        let info = type_info(&ty);
        let words = record(info, vec![("s", vec![str_new("hi")]), ("n", vec![7])]);
        assert_eq!(words.len(), 2);
        assert_eq!(words[0], 7);
        let owned = Owned::new(words, info.layout().clone());
        // SAFETY: the record owns the string word, which is live until `owned` is dropped.
        assert_eq!(unsafe { str_get(owned.words()[1]) }, "hi");
    }
    assert_eq!(live_objects(), start, "dropping the record releases its string");
}

#[test]
fn small_tuple_is_its_items_in_order_and_a_wide_one_is_boxed() {
    install();
    let start = live_objects();
    {
        let small = Ty::Tuple(vec![Ty::Int, Ty::Bool]);
        let info = type_info(&small);
        assert_eq!(tuple(info, vec![vec![4], vec![1]]), vec![4, 1]);
        let wide = Ty::Tuple(vec![Ty::Int; 5]);
        let info = type_info(&wide);
        let words = tuple(info, (1..=5).map(|n| vec![n]).collect());
        assert_eq!(words.len(), 1);
        let owned = Owned::new(words, info.layout().clone());
        // SAFETY: the boxed tuple is live until `owned` is dropped.
        assert_eq!(unsafe { boxed_words(owned.words()[0]) }, &[1, 2, 3, 4, 5]);
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn wide_record_is_one_boxed_pointer() {
    install();
    let start = live_objects();
    {
        // Five int fields exceed the four unboxed words: the record is one pointer to a boxed object.
        let fields: Vec<(String, Ty)> = ["a", "b", "c", "d", "e"].iter().map(|n| (label(n), Ty::Int)).collect();
        let ty = Ty::Record(fields, None);
        let info = type_info(&ty);
        assert_eq!(info.layout().words(), 1);
        let words = record(
            info,
            vec![("e", vec![5]), ("d", vec![4]), ("c", vec![3]), ("b", vec![2]), ("a", vec![1])],
        );
        assert_eq!(words.len(), 1);
        let owned = Owned::new(words, info.layout().clone());
        // SAFETY: the boxed object is live until `owned` is dropped.
        assert_eq!(unsafe { boxed_words(owned.words()[0]) }, &[1, 2, 3, 4, 5]);
    }
    assert_eq!(live_objects(), start);
}

#[test]
#[should_panic(expected = "no field")]
fn record_rejects_an_unknown_field() {
    install();
    let ty = Ty::Record(vec![(label("a"), Ty::Int)], None);
    record(type_info(&ty), vec![("z", vec![1])]);
}

#[test]
fn tag_of_finds_a_variant_by_name() {
    install();
    assert_eq!(tag_of(type_info(&payload_enum()), "Nothing"), 0);
    assert_eq!(tag_of(type_info(&payload_enum()), "Just"), 1);
    assert_eq!(tag_of(type_info(&plain_enum()), "On"), 1);
}

#[test]
#[should_panic(expected = "no variant")]
fn tag_of_rejects_an_unknown_variant() {
    install();
    tag_of(type_info(&plain_enum()), "Maybe");
}

#[test]
fn enum_without_payload_is_its_tag() {
    install();
    let info = type_info(&plain_enum());
    assert_eq!(variant(info, 1, Vec::new(), &[]), vec![1]);
}

#[test]
fn variant_with_payload_is_a_pointer_to_its_tag_and_payload() {
    install();
    let start = live_objects();
    {
        let info = type_info(&payload_enum());
        let words = variant(info, 1, vec![(Ty::Str, vec![true])], &[str_new("hi")]);
        assert_eq!(words.len(), 1);
        let owned = Owned::new(words, info.layout().clone());
        // SAFETY: the variant object is live until `owned` is dropped.
        let (tag, payload) = unsafe { (variant_tag(owned.words()[0]), variant_payload(owned.words()[0])) };
        assert_eq!(tag, 1);
        // SAFETY: the payload's string is owned by the variant, live until `owned` is dropped.
        assert_eq!(unsafe { str_get(payload[0]) }, "hi");
    }
    assert_eq!(live_objects(), start, "dropping the variant releases its payload");
}

#[test]
fn fieldless_variant_of_an_enum_with_payload_is_still_a_pointer() {
    install();
    let start = live_objects();
    {
        let info = type_info(&payload_enum());
        let words = variant(info, 0, Vec::new(), &[]);
        assert_eq!(words.len(), 1);
        let owned = Owned::new(words, info.layout().clone());
        // SAFETY: the variant object is live until `owned` is dropped.
        assert_eq!(unsafe { variant_tag(owned.words()[0]) }, 0);
    }
    assert_eq!(live_objects(), start);
}
