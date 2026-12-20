//! Round trips `Value -> kachel-rt words -> Value` for every value kind of the layout table (ADR 0036, M3-04).
//! After each round trip the live-object counter is back at its start.

use super::{from_rt, infer_holes, to_rt, ProgramDecls};
use crate::interp::{legacy_in, CallFrame, Closure, ElementValue, Key, Value};
use kachel_rt::subst::Subst;
use kachel_rt::natives::re::Compiled;
use crate::{EnumDef, Program};
use indexmap::IndexMap;
use kachel_rt::Layout;
use kachel_sema::{Builtin, Ty};
use std::rc::Rc;

/// The program's enums: a plain one (index 0, id 10) and one with payload variants (index 1, id 11).
fn program() -> Program {
    Program {
        functions: Vec::new(),
        global_count: 0,
        inits: Vec::new(),
        main: None,
        enums: vec![
            EnumDef {
                name: "Plain".into(),
                id: 10,
                prelude: false,
                params: Vec::new(),
                variants: vec![("A".into(), Vec::new()), ("B".into(), Vec::new())],
            },
            EnumDef {
                name: "Shape".into(),
                id: 11,
                prelude: false,
                params: Vec::new(),
                variants: vec![("Empty".into(), Vec::new()), ("Named".into(), vec![Ty::Int]), ("Pair".into(), vec![Ty::Int, Ty::Int])],
            },
        ],
        tests: Vec::new(),
        components: Vec::new(),
        sources: Vec::new(),
    }
}

fn plain_ty() -> Ty {
    Ty::Enum { id: 10, name: "Plain".into(), args: Vec::new() }
}

fn shape_ty() -> Ty {
    Ty::Enum { id: 11, name: "Shape".into(), args: Vec::new() }
}

fn record_ty(fields: &[(&str, Ty)]) -> Ty {
    Ty::Record(fields.iter().map(|(l, t)| (l.to_string(), t.clone())).collect(), None)
}

fn record_value(fields: &[(&str, Value)]) -> Value {
    Value::Record(Rc::new(fields.iter().map(|(l, v)| (Rc::from(*l), v.clone())).collect()))
}

fn str_value(s: &str) -> Value {
    Value::Str(Rc::from(s))
}

/// Converts `value` to words, checks the words against the layout of `ty`, reads them back, and checks that no heap
/// object is left.
fn round_trip(value: &Value, ty: &Ty) -> Value {
    let prog = program();
    let start = kachel_rt::live_objects();
    let owned = to_rt(value, ty, &prog).expect("the value converts");
    assert_eq!(
        owned.layout(),
        &Layout::of(ty, &ProgramDecls(&prog)),
        "the words follow the layout of {ty}"
    );
    let back = from_rt(&owned, ty, &prog).expect("the words read back");
    drop(owned);
    assert_eq!(kachel_rt::live_objects(), start, "no heap object is left after the round trip");
    back
}

fn check(value: Value, ty: Ty) {
    assert_eq!(round_trip(&value, &ty), value);
}

#[test]
fn scalars_round_trip() {
    check(Value::Int(-3), Ty::Int);
    check(Value::Float(2.5), Ty::Float);
    check(Value::Length(1.5), Ty::Length);
    check(Value::Duration(90), Ty::Duration);
    check(Value::Time(1_700_000_000_000), Ty::Time);
    check(Value::Bool(true), Ty::Bool);
    check(Value::Bool(false), Ty::Bool);
    check(Value::Color([1, 2, 3, 255]), Ty::Color);
    check(Value::Unit, Ty::Unit);
}

#[test]
fn range_round_trips() {
    check(Value::Range(1, 5), Ty::Range);
}

#[test]
fn strings_round_trip_including_the_empty_one() {
    check(str_value("h\u{e9}llo"), Ty::Str);
    check(str_value(""), Ty::Str);
}

#[test]
fn regex_is_an_opaque_object_and_keeps_its_pattern() {
    let re = Value::Regex(Rc::new(Compiled { pattern: "a+".to_string(), regex: regex::Regex::new("a+").unwrap() }));
    check(re, Ty::Regex);
}

#[test]
fn arrays_round_trip_including_the_empty_one() {
    check(Value::Array(Rc::new(vec![str_value("a"), str_value("b")])), Ty::Array(Box::new(Ty::Str)));
    check(Value::Array(Rc::new(Vec::new())), Ty::Array(Box::new(Ty::Str)));
    check(Value::Array(Rc::new(vec![Value::Unit; 3])), Ty::Array(Box::new(Ty::Unit)));
}

#[test]
fn maps_round_trip_in_insertion_order() {
    let mut m = IndexMap::new();
    m.insert(Key(str_value("k")), Value::Int(1));
    m.insert(Key(str_value("j")), Value::Int(2));
    check(Value::Map(Rc::new(m)), Ty::Map(Box::new(Ty::Str), Box::new(Ty::Int)));
}

#[test]
fn a_closure_with_its_environment_round_trips() {
    let big = Value::Tuple(Rc::from(vec![Value::Int(1), Value::Int(2), Value::Int(3), Value::Int(4), str_value("x")]));
    let closure = Value::Closure(Rc::new(Closure { func: 3, env: vec![Value::Int(5), str_value("x"), big], subst: Default::default() }));
    let ty = Ty::Fn(vec![Ty::Int], Box::new(Ty::Int));
    let back = round_trip(&closure, &ty);
    let (Value::Closure(a), Value::Closure(b)) = (&closure, &back) else {
        panic!("a closure reads back as a closure: {back:?}")
    };
    assert_eq!(a.func, b.func);
    assert_eq!(a.env, b.env);
}

#[test]
fn a_top_level_function_is_a_closure_with_an_empty_environment() {
    // A `Value::Function` reads back as a closure with no environment: the same function id, one pointer word.
    let ty = Ty::Fn(vec![], Box::new(Ty::Unit));
    let back = round_trip(&Value::Function(7), &ty);
    let Value::Closure(c) = back else { panic!("a closure reads back as a closure") };
    assert_eq!((c.func, c.env.len()), (7, 0));
}

#[test]
fn a_closure_reads_back_with_the_substitution_of_its_instance() {
    // The substitution of the frame that made the lambda is in the instance table: the closure word names it.
    let subst: Subst = [(4, Ty::Int)].into_iter().collect();
    let closure = Value::Closure(Rc::new(Closure { func: 5, env: vec![Value::Int(1)], subst: subst.clone() }));
    let back = round_trip(&closure, &Ty::Fn(Vec::new(), Box::new(Ty::Int)));
    let Value::Closure(c) = back else { panic!("a closure reads back as a closure") };
    assert_eq!((c.func, &c.subst), (5, &subst));
}

#[test]
fn a_built_in_value_names_its_built_in() {
    let info = kachel_rt::type_info(&Ty::Fn(vec![Ty::Int, Ty::Int], Box::new(Ty::Int)));
    let value = super::builtin_value(info, Builtin::Min);
    assert!(matches!(super::named_of(&value), super::Named::Builtin(Builtin::Min)));
}

#[test]
fn a_fieldless_enum_is_one_unboxed_tag_word() {
    let v = Value::Variant { enum_id: 0, tag: 1, payload: Rc::from(Vec::new()) };
    check(v.clone(), plain_ty());
    let owned = to_rt(&v, &plain_ty(), &program()).unwrap();
    assert_eq!(owned.words(), &[1]);
    assert_eq!(owned.layout().ptrs(), &[false]);
}

#[test]
fn an_enum_with_payload_is_a_heap_object_for_every_variant() {
    let named = Value::Variant { enum_id: 1, tag: 1, payload: Rc::from(vec![str_value("box")]) };
    check(named, shape_ty());
    let pair = Value::Variant { enum_id: 1, tag: 2, payload: Rc::from(vec![Value::Int(4), str_value("p")]) };
    check(pair, shape_ty());
    let empty = Value::Variant { enum_id: 1, tag: 0, payload: Rc::from(Vec::new()) };
    check(empty.clone(), shape_ty());
    let owned = to_rt(&empty, &shape_ty(), &program()).unwrap();
    assert_eq!(owned.layout().ptrs(), &[true], "a fieldless variant of an enum with payload is still a pointer");
}

#[test]
fn a_small_tuple_is_unboxed() {
    let t = Value::Tuple(Rc::from(vec![Value::Int(1), str_value("x"), Value::Bool(true)]));
    let ty = Ty::Tuple(vec![Ty::Int, Ty::Str, Ty::Bool]);
    check(t.clone(), ty.clone());
    let owned = to_rt(&t, &ty, &program()).unwrap();
    assert_eq!(owned.layout().ptrs(), &[false, true, false]);
}

#[test]
fn a_small_record_is_unboxed_in_label_order() {
    let r = record_value(&[("a", Value::Int(1)), ("b", str_value("x"))]);
    let ty = record_ty(&[("a", Ty::Int), ("b", Ty::Str)]);
    check(r, ty);
}

#[test]
fn a_big_tuple_and_a_big_record_are_boxed_and_round_trip() {
    let big_tuple = Value::Tuple(Rc::from(vec![
        Value::Int(1),
        Value::Int(2),
        Value::Int(3),
        Value::Int(4),
        str_value("five"),
    ]));
    let tuple_ty = Ty::Tuple(vec![Ty::Int, Ty::Int, Ty::Int, Ty::Int, Ty::Str]);
    check(big_tuple.clone(), tuple_ty.clone());
    let owned = to_rt(&big_tuple, &tuple_ty, &program()).unwrap();
    assert_eq!(owned.layout().ptrs(), &[true], "a big tuple is one boxed pointer");

    let big_record = record_value(&[
        ("a", Value::Int(1)),
        ("b", Value::Bool(false)),
        ("c", Value::Int(3)),
        ("d", Value::Int(4)),
        ("e", str_value("five")),
    ]);
    check(
        big_record,
        record_ty(&[("a", Ty::Int), ("b", Ty::Bool), ("c", Ty::Int), ("d", Ty::Int), ("e", Ty::Str)]),
    );
}

#[test]
fn nested_combinations_round_trip() {
    // A small tuple inside a big record, an array of big tuples, and a payload that is a big tuple.
    let inner = Value::Tuple(Rc::from(vec![Value::Int(1), str_value("s")]));
    let big = Value::Tuple(Rc::from(vec![Value::Int(1), Value::Int(2), Value::Int(3), Value::Int(4), Value::Int(5)]));
    let big_ty = Ty::Tuple(vec![Ty::Int; 5]);

    let record = record_value(&[
        ("inner", inner.clone()),
        ("b", Value::Bool(true)),
        ("c", Value::Int(3)),
        ("d", Value::Int(4)),
        ("e", str_value("five")),
    ]);
    let record_t = record_ty(&[
        ("inner", Ty::Tuple(vec![Ty::Int, Ty::Str])),
        ("b", Ty::Bool),
        ("c", Ty::Int),
        ("d", Ty::Int),
        ("e", Ty::Str),
    ]);
    check(record, record_t);

    check(
        Value::Array(Rc::new(vec![big.clone(), big.clone()])),
        Ty::Array(Box::new(big_ty.clone())),
    );

    let payload = Value::Variant { enum_id: 1, tag: 2, payload: Rc::from(vec![big, Value::Bool(false)]) };
    check(payload, shape_ty());
}

#[test]
fn a_builtin_round_trips_as_a_function_value() {
    check(Value::Builtin(Builtin::Print), Ty::Fn(vec![], Box::new(Ty::Unit)));
    check(Value::Builtin(Builtin::Sort), Ty::Fn(vec![], Box::new(Ty::Unit)));
}

#[test]
fn a_signal_handle_is_one_unboxed_word_and_round_trips() {
    // M3-07: a signal handle is one scalar word (ADR 0036, "Signals and UI"); the id keeps its generation.
    let id = crate::signal::NodeId::from_word((7u64 << 32) | 3);
    let value = Value::Signal(id);
    let prog = program();
    let owned = to_rt(&value, &Ty::Signal, &prog).expect("a signal converts");
    assert_eq!(owned.words(), &[(7u64 << 32) | 3]);
    assert_eq!(owned.layout(), &Layout::from_ptrs(vec![false]));
    assert_eq!(from_rt(&owned, &Ty::Signal, &prog).expect("the word reads back"), value);
    assert_eq!(super::infer(&value, &prog).expect("a signal has a type"), Ty::Signal);
    check(value, Ty::Signal);
}

#[test]
fn an_element_is_an_opaque_object_with_its_props_and_children() {
    // M3-07: an element and a region are opaque objects of type `Element`, one pointer word each (ADR 0036).
    let prog = program();
    let start = kachel_rt::live_objects();
    let spacing = to_rt(&Value::Length(4.0), &Ty::Length, &prog).expect("a length converts");
    let child = ElementValue { kind: crate::ElementKind::Text, props: Vec::new(), children: Vec::new() };
    let child = Value::Element(Rc::new(child));
    let child = to_rt(&child, &Ty::Element, &prog).expect("an element converts");
    let element = ElementValue {
        kind: crate::ElementKind::Row,
        props: vec![(Rc::from("spacing"), spacing)],
        children: vec![child],
    };
    let value = Value::Element(Rc::new(element));
    let owned = to_rt(&value, &Ty::Element, &prog).expect("an element converts");
    assert_eq!(owned.layout(), &Layout::from_ptrs(vec![true]));
    assert!(matches!(super::element_or_region(&owned), super::ElementOrRegion::Element(e) if e.children.len() == 1));
    let back = from_rt(&owned, &Ty::Element, &prog).expect("the element reads back");
    assert_eq!(back, value);
    drop((owned, back, value));
    assert_eq!(kachel_rt::live_objects(), start, "no heap object is left after the round trip");
}

/// `legacy` reads an owned value back as the value it holds, at the type of its expression (ADR 0036, "Interpreter
/// (M3-08)", group G0). `to_rt` of an owned value gives its words again, and its type is the type it was made with.
#[test]
fn an_owned_value_is_read_back_by_legacy() {
    let prog = program();
    let frame = CallFrame {
        func: 0,
        instance: 0,
        subst: Subst::new(),
    };
    let start = kachel_rt::live_objects();
    let cases = [
        (Value::Int(-7), Ty::Int),
        (str_value("kachel"), Ty::Str),
        (Value::Tuple(Rc::from(vec![Value::Int(1), Value::Bool(true)])), Ty::Tuple(vec![Ty::Int, Ty::Bool])),
        (
            record_value(&[("a", Value::Int(1)), ("b", str_value("x"))]),
            record_ty(&[("a", Ty::Int), ("b", Ty::Str)]),
        ),
        (Value::Variant { enum_id: 0, tag: 1, payload: Rc::from(Vec::<Value>::new()) }, plain_ty()),
    ];
    for (value, ty) in cases {
        let owned = to_rt(&value, &ty, &prog).expect("the value converts");
        let words = owned.words().to_vec();
        let back = legacy_in(&prog, &frame, Value::Rt(owned.clone()), &ty);
        assert_eq!(back, value);
        let again = to_rt(&Value::Rt(owned.clone()), &ty, &prog).expect("an owned value converts");
        assert_eq!(again.words(), words.as_slice());
        assert_eq!(infer_holes(&Value::Rt(owned), &prog).expect("the type is known"), ty);
    }
    assert_eq!(kachel_rt::live_objects(), start, "no heap object is left after the round trips");
}
