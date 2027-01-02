//! Tests of the interned types over several programs (ADR 0110, "Reloads (#282)"): a reload and each compile install the
//! enums again, and a type that did not change must not be interned, and so leaked, once more.

use kachel_sema::Ty;

use crate::typeinfo::{install_enums, type_info, EnumDecl, TypeInfo};

fn shape(payload: usize) -> EnumDecl {
    EnumDecl { id: 41, variants: vec![("Dot".to_string(), 0), ("Line".to_string(), payload)] }
}

fn shapes() -> &'static TypeInfo {
    type_info(&Ty::Tuple(vec![Ty::Str, Ty::Enum { id: 41, name: "Shape".into(), args: vec![] }]))
}

#[test]
fn a_type_is_interned_once_for_all_programs_and_threads() {
    install_enums(&[shape(1)]);
    let first = shapes();
    install_enums(&[shape(1)]);
    assert!(std::ptr::eq(first, shapes()), "the next program finds the entry of the one before");
    let other = std::thread::spawn(|| {
        install_enums(&[shape(1)]);
        std::ptr::from_ref(shapes()) as usize
    });
    let other = other.join().expect("the thread ends");
    assert_eq!(other, std::ptr::from_ref(first) as usize, "a compile thread finds it too");
}

#[test]
fn an_enum_that_gained_a_payload_has_a_new_entry() {
    install_enums(&[shape(0)]);
    let without = shapes();
    install_enums(&[shape(1)]);
    let with = shapes();
    assert_ne!(without.layout(), with.layout(), "the payload changes the layout");
    install_enums(&[shape(0)]);
    assert!(std::ptr::eq(without, shapes()), "the old layout finds its own entry again");
}
