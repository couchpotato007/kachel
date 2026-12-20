//! Item and field access and the `with` update of owned tuples and records (ADR 0036, "Interpreter (M3-08)", G2): the
//! offsets follow the layout of the type, a field read keeps its own references, and an update changes an unshared
//! object in place and copies a shared one.

use kachel_sema::Ty;

use crate::build::{record, tuple};
use crate::heap::{str_get, str_new};
use crate::typeinfo::type_info;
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
