//! `std/json` encoding on the runtime layout (ADR 0036, "Services (M3-06)"): the words of a value of a type, written as the
//! JSON text ADR 0020 gives. The expected texts are written by hand.

use kachel_sema::Ty;

use super::json::encode;
use crate::build::{record, variant};
use crate::heap::{array_new, map_new, str_new, Part};
use crate::typeinfo::{install_enums, install_option, type_info, EnumDecl};
use crate::{live_objects, Owned};

const OPTION: usize = 401;
const MODE: usize = 402;
/// A user enum that is also called `Option`: it is not the prelude's.
const USER_OPTION: usize = 403;

fn install() {
    install_enums(&[
        EnumDecl { id: OPTION, variants: vec![("None".to_string(), 0), ("Some".to_string(), 1)] },
        EnumDecl {
            id: MODE,
            variants: vec![("Off".to_string(), 0), ("Shape".to_string(), 1), ("Pair".to_string(), 2)],
        },
        EnumDecl { id: USER_OPTION, variants: vec![("None".to_string(), 0), ("Some".to_string(), 1)] },
    ]);
    install_option(OPTION);
}

fn option(item: Ty) -> Ty {
    Ty::Enum { id: OPTION, name: "Option".to_string(), args: vec![item] }
}

fn mode() -> Ty {
    Ty::Enum { id: MODE, name: "Mode".to_string(), args: Vec::new() }
}

fn int_part() -> Part {
    (Ty::Int, vec![false])
}

/// The text `encode` gives for the words `words` of type `ty`; the words are released afterwards.
fn text(ty: &Ty, words: Vec<u64>) -> String {
    let owned = Owned::new(words, type_info(ty).layout().clone());
    encode(ty, owned.words())
}

#[test]
fn scalars_are_written_as_json_scalars() {
    install();
    assert_eq!(text(&Ty::Int, vec![(-3i64) as u64]), "-3");
    assert_eq!(text(&Ty::Float, vec![2.0f64.to_bits()]), "2.0");
    assert_eq!(text(&Ty::Bool, vec![1]), "true");
    assert_eq!(text(&Ty::Unit, Vec::new()), "null");
}

#[test]
fn a_color_is_its_hex_text_with_red_in_the_lowest_byte() {
    install();
    assert_eq!(text(&Ty::Color, vec![0x4433_2211]), "\"#11223344\"");
}

#[test]
fn a_string_is_quoted_and_escaped() {
    install();
    let start = live_objects();
    assert_eq!(text(&Ty::Str, vec![str_new("a\"b\n")]), "\"a\\\"b\\n\"");
    assert_eq!(live_objects(), start);
}

#[test]
fn a_none_record_field_is_left_out_and_a_some_one_is_written() {
    install();
    let ty = Ty::Record(vec![("a".to_string(), Ty::Int), ("b".to_string(), option(Ty::Int))], None);
    let info = type_info(&ty);
    let none = variant(type_info(&option(Ty::Int)), 0, Vec::new(), &[]);
    let words = record(info, vec![("a", vec![1]), ("b", none)]);
    assert_eq!(text(&ty, words), "{\"a\":1}");
    let some = variant(type_info(&option(Ty::Int)), 1, vec![int_part()], &[7]);
    let words = record(info, vec![("a", vec![1]), ("b", some)]);
    assert_eq!(text(&ty, words), "{\"a\":1,\"b\":7}");
}

#[test]
fn an_option_is_null_or_its_item() {
    install();
    let ty = option(Ty::Int);
    let info = type_info(&ty);
    assert_eq!(text(&ty, variant(info, 0, Vec::new(), &[])), "null");
    assert_eq!(text(&ty, variant(info, 1, vec![int_part()], &[5])), "5");
}

#[test]
fn enums_are_named_by_their_variant_with_the_payload_tagged() {
    install();
    let ty = mode();
    let info = type_info(&ty);
    // A variant without payload is its name; one payload, an object with the name; several, an array of them.
    // `Mode` has payload variants, so every value of it is a pointer, fieldless ones included.
    assert_eq!(text(&ty, variant(info, 0, Vec::new(), &[])), "\"Off\"");
    assert_eq!(text(&ty, variant(info, 1, vec![int_part()], &[3])), "{\"Shape\":3}");
    let pair = variant(info, 2, vec![int_part(), int_part()], &[1, 2]);
    assert_eq!(text(&ty, pair), "{\"Pair\":[1,2]}");
}

#[test]
fn arrays_and_maps_keep_their_order() {
    install();
    let array = Ty::Array(Box::new(Ty::Int));
    assert_eq!(text(&array, vec![array_new(Ty::Int, vec![false], 2, vec![1, 2])]), "[1,2]");
    let map = Ty::Map(Box::new(Ty::Str), Box::new(Ty::Int));
    let entries = vec![(vec![str_new("k")], vec![1]), (vec![str_new("j")], vec![2])];
    assert_eq!(text(&map, vec![map_new((Ty::Str, vec![true]), int_part(), entries)]), "{\"k\":1,\"j\":2}");
}

#[test]
fn a_user_enum_called_option_encodes_as_an_enum() {
    install();
    let user = Ty::Enum { id: USER_OPTION, name: "Option".to_string(), args: vec![Ty::Int] };
    assert_eq!(text(&user, variant(type_info(&user), 1, vec![int_part()], &[7])), r#"{"Some":7}"#);
    assert_eq!(text(&user, variant(type_info(&user), 0, Vec::new(), &[])), r#""None""#);
}
