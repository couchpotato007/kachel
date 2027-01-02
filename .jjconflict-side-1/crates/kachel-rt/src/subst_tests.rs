//! Matching, application and instance ids of the frame substitution (ADR 0036, "Interpreter (M3-08)").

use crate::subst::{apply, close, has_var, instance, instance_of, matches, Subst};
use kachel_sema::Ty;

fn rec(fields: &[(&str, Ty)], tail: Option<u32>) -> Ty {
    Ty::Record(fields.iter().map(|(l, t)| (l.to_string(), t.clone())).collect(), tail)
}

#[test]
fn a_variable_of_a_function_type_is_bound_by_the_argument() {
    // map-like: fn([a], fn(a) b) against [int] and fn(int) str binds a = int and b = str.
    let pattern = Ty::Fn(vec![Ty::Array(Box::new(Ty::Var(1)))], Box::new(Ty::Var(2)));
    let concrete = Ty::Fn(vec![Ty::Array(Box::new(Ty::Int))], Box::new(Ty::Str));
    let mut s = Subst::new();
    assert!(matches(&pattern, &concrete, &mut s));
    assert_eq!(s.get(&1), Some(&Ty::Int));
    assert_eq!(s.get(&2), Some(&Ty::Str));
    assert_eq!(apply(&Ty::Var(2), &s), Ty::Str);
}

#[test]
fn a_repeated_variable_must_match_the_same_type() {
    let pattern = Ty::Tuple(vec![Ty::Var(1), Ty::Var(1)]);
    assert!(!matches(&pattern, &Ty::Tuple(vec![Ty::Int, Ty::Str]), &mut Subst::new()));
    assert!(matches(&pattern, &Ty::Tuple(vec![Ty::Int, Ty::Int]), &mut Subst::new()));
}

#[test]
fn an_open_row_takes_the_fields_the_pattern_does_not_name() {
    // get_name(r) with r: {name: a | row 9} against {name: str, size: int}: a = str, row 9 = {size: int}.
    let pattern = rec(&[("name", Ty::Var(7))], Some(9));
    let concrete = rec(&[("name", Ty::Str), ("size", Ty::Int)], None);
    let mut s = Subst::new();
    assert!(matches(&pattern, &concrete, &mut s));
    assert_eq!(s.get(&7), Some(&Ty::Str));
    assert_eq!(s.get(&9), Some(&rec(&[("size", Ty::Int)], None)));
    assert_eq!(apply(&rec(&[("name", Ty::Var(7))], Some(9)), &s), concrete);
}

#[test]
fn a_closed_row_must_name_every_field() {
    let pattern = rec(&[("name", Ty::Var(7))], None);
    let concrete = rec(&[("name", Ty::Str), ("size", Ty::Int)], None);
    assert!(!matches(&pattern, &concrete, &mut Subst::new()));
}

#[test]
fn an_unbound_variable_closes_to_unit() {
    // `[]` passed nowhere: its element variable is not bound, so the type is [unit].
    let ty = Ty::Array(Box::new(Ty::Var(5)));
    assert_eq!(close(&ty, &Subst::new()), Ty::Array(Box::new(Ty::Unit)));
    let mut s = Subst::new();
    s.insert(5, Ty::Int);
    assert_eq!(close(&ty, &s), Ty::Array(Box::new(Ty::Int)));
}

#[test]
fn closing_reaches_every_level_and_what_the_variables_stand_for() {
    // {inner: [{a: x5 | row 6}], z: x7} with row 6 = {b: x8 | row 9}: the bound row is sorted in and closed itself, and an
    // unbound variable is unit at any depth, also when `s` binds a variable of the same number elsewhere.
    let alias = |ty: Ty| Ty::Alias { name: "Name".into(), args: Vec::new(), ty: Box::new(ty) };
    let inner = rec(&[("c", Ty::Var(5))], Some(6));
    let ty = rec(&[("inner", alias(Ty::Array(Box::new(inner)))), ("z", Ty::Var(7))], Some(10));
    let mut s = Subst::new();
    s.insert(5, alias(Ty::Int));
    s.insert(6, rec(&[("b", Ty::Var(5))], Some(9)));
    let closed = rec(&[("b", Ty::Unit), ("c", Ty::Int)], None);
    assert_eq!(close(&ty, &s), rec(&[("inner", Ty::Array(Box::new(closed))), ("z", Ty::Unit)], None));
}

#[test]
fn an_enum_matches_by_id_and_arguments() {
    let option = |arg: Ty| Ty::Enum { id: 3, name: "Option".into(), args: vec![arg] };
    let mut s = Subst::new();
    assert!(matches(&option(Ty::Var(1)), &option(Ty::Float), &mut s));
    assert_eq!(s.get(&1), Some(&Ty::Float));
    let other = Ty::Enum { id: 4, name: "Option".into(), args: vec![Ty::Float] };
    assert!(!matches(&option(Ty::Var(1)), &other, &mut Subst::new()));
}

#[test]
fn instances_are_interned_by_function_and_substitution() {
    let mut a = Subst::new();
    a.insert(1, Ty::Int);
    let mut b = Subst::new();
    b.insert(1, Ty::Str);
    let first = instance(40, &a);
    assert_eq!(instance(40, &a), first);
    assert_ne!(instance(40, &b), first);
    assert_ne!(instance(41, &a), first);
    assert_eq!(instance_of(first), (40, a));
}

#[test]
fn a_type_with_a_variable_or_an_open_row_has_variables() {
    let row = Ty::Record(vec![("a".to_string(), Ty::Int)], Some(3));
    assert!(has_var(&Ty::Array(Box::new(Ty::Var(1)))));
    assert!(has_var(&Ty::Tuple(vec![Ty::Int, Ty::Map(Box::new(Ty::Str), Box::new(Ty::Var(2)))])));
    assert!(has_var(&row));
    assert!(!has_var(&Ty::Record(vec![("a".to_string(), Ty::Int)], None)));
    assert!(!has_var(&Ty::Fn(vec![Ty::Int], Box::new(Ty::Array(Box::new(Ty::Str))))));
}
