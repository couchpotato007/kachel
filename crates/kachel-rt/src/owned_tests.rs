//! Item and field access and the `with` update of owned tuples and records (ADR 0036, "Interpreter (M3-08)", G2): the
//! offsets follow the layout of the type, a field read keeps its own references, and an update changes an unshared
//! object in place and copies a shared one.

use kachel_sema::Ty;

use crate::build::{record, tuple};
use crate::heap::{str_get, str_new};
use crate::typeinfo::type_info;
use crate::Step;
use crate::{live_objects, Owned};

fn label(name: &str) -> String {
    name.to_string()
}

fn int(n: i64) -> Owned {
    Owned::new(vec![n as u64], type_info(&Ty::Int))
}

/// A record of five ints `a` to `e`: five words, so the record is boxed.
fn five_ints() -> Ty {
    Ty::Record(["a", "b", "c", "d", "e"].iter().map(|n| (label(n), Ty::Int)).collect(), None)
}

fn five(values: [i64; 5]) -> Owned {
    let ty = five_ints();
    let info = type_info(&ty);
    let fields = ["a", "b", "c", "d", "e"].into_iter().zip(values).map(|(n, v)| (n, vec![v as u64])).collect();
    Owned::new(record(info, fields), info)
}

#[test]
fn field_reads_a_field_by_label_from_a_boxed_record() {
    let start = live_objects();
    {
        let r = five([1, 2, 3, 4, 5]);
        assert_eq!(r.field("e").words(), &[5]);
        assert_eq!(r.field("a").words(), &[1]);
        assert_eq!(r.field("c").info().ty(), &Ty::Int);
        assert_eq!(r.words().len(), 1, "a boxed record is one pointer");
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn item_reads_a_tuple_item_and_keeps_its_string_alive() {
    let start = live_objects();
    {
        let ty = Ty::Tuple(vec![Ty::Int, Ty::Str]);
        let info = type_info(&ty);
        let t = Owned::new(tuple(info, vec![vec![7], vec![str_new("hi")]]), info);
        let s = t.item(1);
        assert_eq!(s.info().ty(), &Ty::Str);
        assert_eq!(t.item(0).words(), &[7]);
        drop(t);
        assert_eq!(unsafe { str_get(s.words()[0]) }, "hi");
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn with_field_changes_an_unshared_boxed_record_in_place() {
    let start = live_objects();
    {
        let r = five([1, 2, 3, 4, 5]);
        let before = r.words()[0];
        let r = r.with_field("c", int(30));
        assert_eq!(r.words()[0], before, "the object is changed in place");
        assert_eq!(r.field("c").words(), &[30]);
        assert_eq!(r.field("d").words(), &[4]);
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn with_field_copies_a_shared_boxed_record() {
    let start = live_objects();
    {
        let r = five([1, 2, 3, 4, 5]);
        let updated = r.clone().with_field("a", int(9));
        assert_ne!(updated.words()[0], r.words()[0], "a shared record is copied");
        assert_eq!(r.field("a").words(), &[1]);
        assert_eq!(updated.field("a").words(), &[9]);
        assert_eq!(updated.field("e").words(), &[5]);
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn with_field_releases_the_string_it_replaces_in_an_unboxed_record() {
    let start = live_objects();
    {
        let ty = Ty::Record(vec![(label("n"), Ty::Int), (label("s"), Ty::Str)], None);
        let info = type_info(&ty);
        let r = Owned::new(record(info, vec![("s", vec![str_new("old")]), ("n", vec![1])]), info);
        let r = r.with_field("s", Owned::new(vec![str_new("new")], type_info(&Ty::Str)));
        assert_eq!(unsafe { str_get(r.field("s").words()[0]) }, "new");
        assert_eq!(r.field("n").words(), &[1]);
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn payload_reads_the_parts_of_a_variant_and_is_empty_for_a_fieldless_one() {
    use crate::build::variant;
    use crate::typeinfo::{install_enums, EnumDecl};
    install_enums(&[EnumDecl { id: 7, variants: vec![("None".to_string(), 0), ("Pair".to_string(), 2)] }]);
    let ty = Ty::Enum { id: 7, name: "Pair".to_string(), args: Vec::new() };
    let info = type_info(&ty);
    let start = live_objects();
    {
        let pair = Owned::new(
            variant(info, 1, vec![(Ty::Int, vec![false]), (Ty::Str, vec![true])], &[7, str_new("hi")]),
            info,
        );
        assert_eq!(pair.tag(), 1);
        let parts = pair.payload();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].words(), &[7]);
        assert_eq!(parts[0].info().ty(), &Ty::Int);
        // SAFETY: the part's string is kept alive by `parts`, which `pair` also keeps alive.
        assert_eq!(unsafe { str_get(parts[1].words()[0]) }, "hi");
        let none = Owned::new(variant(info, 0, Vec::new(), &[]), info);
        assert_eq!(none.tag(), 0);
        assert!(none.payload().is_empty());
    }
    assert_eq!(live_objects(), start, "the parts and the variant release their strings");
}

#[test]
fn retype_gives_an_enum_payload_the_type_of_the_use() {
    use crate::build::variant;
    use crate::typeinfo::{install_enum_types, install_enums, EnumDecl, EnumTypes};
    install_enums(&[EnumDecl { id: 9, variants: vec![("None".to_string(), 0), ("Some".to_string(), 1)] }]);
    install_enum_types(&[EnumTypes {
        id: 9,
        name: "Option".to_string(),
        params: vec![0],
        variants: vec![Vec::new(), vec![Ty::Var(0)]],
    }]);
    let unit_array = Ty::Array(Box::new(Ty::Unit));
    let int_array_ty = Ty::Array(Box::new(Ty::Int));
    let generic = Ty::Enum { id: 9, name: "Option".to_string(), args: vec![unit_array.clone()] };
    let used = Ty::Enum { id: 9, name: "Option".to_string(), args: vec![int_array_ty.clone()] };
    let start = live_objects();
    {
        // `Some([])` as a generalised value: its payload is an empty array of unit.
        let arr_info = type_info(&unit_array);
        let empty = Owned::new(crate::build::array(arr_info, Vec::new()), arr_info);
        let mask = arr_info.layout().ptrs().to_vec();
        let some = Owned::new(
            variant(type_info(&generic), 1, vec![(unit_array.clone(), mask)], &empty.into_words()),
            type_info(&generic),
        );
        let retyped = some.retype(&used);
        assert_eq!(retyped.info().ty(), &used);
        assert_eq!(retyped.tag(), 1);
        let parts = retyped.payload();
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].info().ty(), &int_array_ty);
        assert_eq!(parts[0].array_len(), 0);
        let none = Owned::new(variant(type_info(&generic), 0, Vec::new(), &[]), type_info(&generic)).retype(&used);
        assert_eq!(none.tag(), 0);
        assert!(none.payload().is_empty());
    }
    assert_eq!(live_objects(), start, "the retyped value releases what the generalised one held");
}

fn int_array(values: &[i64]) -> Owned {
    let ty = Ty::Array(Box::new(Ty::Int));
    let info = type_info(&ty);
    let elems = values.iter().map(|v| vec![*v as u64]).collect();
    Owned::new(crate::build::array(info, elems), info)
}

fn ints_of(array: &Owned) -> Vec<i64> {
    (0..array.array_len()).map(|i| array.element(i).words()[0] as i64).collect()
}

#[test]
fn push_grows_an_unshared_array_in_place() {
    let start = live_objects();
    {
        let mut a = int_array(&[]);
        let p = a.words()[0];
        for i in 0..100 {
            a = a.push(int(i));
        }
        assert_eq!(a.words()[0], p, "an unshared array keeps its object");
        assert_eq!(ints_of(&a), (0..100).collect::<Vec<i64>>());
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn push_copies_a_shared_array_and_keeps_the_old_elements() {
    let start = live_objects();
    {
        let a = int_array(&[1, 2]);
        let b = a.clone();
        let grown = b.push(int(3));
        assert_ne!(grown.words()[0], a.words()[0]);
        assert_eq!(ints_of(&a), vec![1, 2]);
        assert_eq!(ints_of(&grown), vec![1, 2, 3]);
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn a_hundred_thousand_pushes_take_linear_time() {
    let started = std::time::Instant::now();
    let mut a = int_array(&[]);
    for i in 0..100_000 {
        a = a.push(int(i));
    }
    assert_eq!(a.array_len(), 100_000);
    assert_eq!(a.element(99_999).words()[0], 99_999);
    assert!(started.elapsed().as_secs_f64() < 2.0, "100 000 pushes took {:?}", started.elapsed());
}

#[test]
fn set_path_changes_an_element_in_place_when_unshared() {
    let start = live_objects();
    {
        let a = int_array(&[1, 2, 3]);
        let p = a.words()[0];
        let a = a.set_path(&[Step::Index(1)], int(9));
        assert_eq!(a.words()[0], p);
        assert_eq!(ints_of(&a), vec![1, 9, 3]);
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn set_path_copies_a_shared_array_first() {
    let start = live_objects();
    {
        let a = int_array(&[1, 2, 3]);
        let b = a.clone();
        let b = b.set_path(&[Step::Index(0)], int(7));
        assert_eq!(ints_of(&a), vec![1, 2, 3]);
        assert_eq!(ints_of(&b), vec![7, 2, 3]);
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn set_path_reaches_a_field_of_an_element() {
    let start = live_objects();
    {
        let rec_ty = five_ints();
        let rec_info = type_info(&rec_ty);
        let elem_ty = Ty::Array(Box::new(rec_ty.clone()));
        let elems: Vec<Vec<u64>> = (0..2)
            .map(|k| {
                let fields = ["a", "b", "c", "d", "e"].into_iter().map(|n| (n, vec![k])).collect();
                record(rec_info, fields)
            })
            .collect();
        let arr = Owned::new(crate::build::array(type_info(&elem_ty), elems), type_info(&elem_ty));
        let updated = arr.set_path(&[Step::Index(1), Step::Field("c")], int(42));
        assert_eq!(updated.element(1).field("c").words(), &[42]);
        assert_eq!(updated.element(1).field("a").words(), &[1]);
        assert_eq!(updated.element(0).field("c").words(), &[0]);
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn check_path_reports_an_index_outside_the_array() {
    let a = int_array(&[1, 2]);
    assert!(a.check_path(&[Step::Index(1)]).is_ok());
    assert_eq!(a.check_path(&[Step::Index(2)]), Err(crate::OutOfBounds { index: 2, len: 2 }));
    assert_eq!(a.check_path(&[Step::Index(-1)]), Err(crate::OutOfBounds { index: -1, len: 2 }));
}

#[test]
fn map_item_gives_the_key_and_the_value_of_an_entry() {
    let start = live_objects();
    {
        let ty = Ty::Map(Box::new(Ty::Int), Box::new(Ty::Str));
        let entries = vec![(vec![5], vec![str_new("five")]), (vec![6], vec![str_new("six")])];
        let m = Owned::new(
            vec![crate::heap::map_new((Ty::Int, vec![false]), (Ty::Str, vec![true]), entries)],
            type_info(&ty),
        );
        assert_eq!(m.map_len(), 2);
        let item = m.map_item(1);
        assert_eq!(item.info().ty(), &Ty::Tuple(vec![Ty::Int, Ty::Str]));
        assert_eq!(item.item(0).words(), &[6]);
        assert_eq!(unsafe { str_get(item.item(1).words()[0]) }, "six");
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn range_gives_its_bounds() {
    let r = Owned::new(vec![3, 7], type_info(&Ty::Range));
    assert_eq!(r.range(), (3, 7));
}

#[test]
fn the_captures_of_a_closure_value_own_their_references() {
    let start = live_objects();
    let fn_info = type_info(&Ty::Fn(Vec::new(), Box::new(Ty::Unit)));
    let env = vec![(Ty::Str, vec![true]), (Ty::Int, vec![false])];
    let words = vec![str_new("captured"), 9];
    let closure = Owned::new(vec![crate::closure_with_instance(3, 0, env, &words)], fn_info);
    let captured = closure.captures();
    assert_eq!(captured.len(), 2);
    assert_eq!(captured[1].words(), &[9]);
    // The captures hold their own references: the closure can go, and the string stays alive.
    drop(closure);
    // SAFETY: the first capture holds the string, and it is alive here.
    assert_eq!(unsafe { str_get(captured[0].words()[0]) }, "captured");
    drop(captured);
    assert_eq!(live_objects(), start);
}
