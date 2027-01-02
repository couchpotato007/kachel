//! Heap objects: reference counts, release, the live-object counter, and the owned wrapper.

use crate::heap::{give_up_live, release, retain, str_get, str_new, take_over_live};
use crate::typeinfo::type_info;
use crate::{allocations, live_objects, live_objects_total, Owned};
use kachel_sema::Ty;

#[test]
fn a_string_is_counted_while_it_lives() {
    let start = live_objects();
    let p = str_new("hello");
    assert_eq!(live_objects(), start + 1);
    // SAFETY: `p` is a string object we own (one reference from `str_new`).
    unsafe {
        assert_eq!(str_get(p), "hello");
        retain(p);
        release(p);
        assert_eq!(live_objects(), start + 1, "one reference is still held");
        release(p);
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn an_empty_string_is_an_object_too() {
    let start = live_objects();
    let p = str_new("");
    // SAFETY: `p` is owned by us and released once.
    unsafe {
        assert_eq!(str_get(p), "");
        release(p);
    }
    assert_eq!(live_objects(), start);
}

use crate::{array_len, array_new, boxed_new, closure_new, map_new, opaque_new, variant_new, Part};

fn str_part() -> Part {
    (Ty::Str, vec![true])
}

fn int_part() -> Part {
    (Ty::Int, vec![false])
}

#[test]
fn an_array_releases_its_elements_when_freed() {
    let start = live_objects();
    let elems = vec![str_new("a"), str_new("b")];
    let arr = array_new(Ty::Str, vec![true], 2, elems);
    assert_eq!(live_objects(), start + 3);
    // SAFETY: `arr` is an array we own, released once below.
    unsafe {
        assert_eq!(array_len(arr), 2);
        release(arr);
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn a_variant_and_a_boxed_tuple_release_their_fields() {
    let start = live_objects();
    let v = variant_new(vec![str_part(), int_part()], 1, &[str_new("x"), 9]);
    let b = boxed_new(vec![int_part(), str_part()], &[3, str_new("y")]);
    assert_eq!(live_objects(), start + 4);
    // SAFETY: both objects are owned by us and released once.
    unsafe {
        assert_eq!(crate::variant_tag(v), 1);
        assert_eq!(crate::variant_payload(v)[1], 9);
        assert_eq!(crate::boxed_words(b)[0], 3);
        release(v);
        release(b);
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn a_map_releases_its_keys_and_values() {
    let start = live_objects();
    let m = map_new(str_part(), int_part(), vec![(vec![str_new("k")], vec![5])]);
    assert_eq!(live_objects(), start + 2);
    // SAFETY: `m` is a map we own, released once.
    unsafe {
        assert_eq!(crate::map_entries(m).len(), 1);
        release(m);
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn a_closure_and_an_opaque_release_what_they_hold() {
    let start = live_objects();
    let c = closure_new(4, vec![str_part()], &[str_new("env")]);
    let o = opaque_new(Box::new(String::from("regex")));
    assert_eq!(live_objects(), start + 3);
    // SAFETY: both objects are owned by us and released once.
    unsafe {
        assert_eq!(crate::closure_func(c), 4);
        assert_eq!(crate::opaque_get(o).downcast_ref::<String>().map(String::as_str), Some("regex"));
        release(c);
        release(o);
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn an_object_shared_by_two_owners_is_freed_once() {
    let start = live_objects();
    let s = str_new("shared");
    // SAFETY: `s` is a string we own; one reference is given to the array, one is kept here.
    unsafe { retain(s) };
    let arr = array_new(Ty::Str, vec![true], 1, vec![s]);
    // SAFETY: `arr` is an array we own, released once; the string outlives it through our own reference.
    unsafe {
        release(arr);
        assert_eq!(str_get(s), "shared");
        release(s);
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn dropping_an_owned_releases_its_pointer_words() {
    let start = live_objects();
    let ty = Ty::Tuple(vec![Ty::Str, Ty::Int, Ty::Str]);
    let owned = Owned::new(vec![str_new("a"), 7, str_new("b")], type_info(&ty));
    assert_eq!(live_objects(), start + 2);
    assert_eq!(owned.words()[1], 7);
    drop(owned);
    assert_eq!(live_objects(), start);
}

#[test]
fn a_clone_of_an_owned_holds_its_own_references() {
    let start = live_objects();
    let ty = Ty::Str;
    let owned = Owned::new(vec![str_new("shared")], type_info(&ty));
    let copy = owned.clone();
    assert_eq!(live_objects(), start + 1, "the clone shares the string object");
    assert_eq!(copy.words(), owned.words());
    drop(owned);
    assert_eq!(live_objects(), start + 1, "the clone keeps the string alive");
    drop(copy);
    assert_eq!(live_objects(), start);
}

#[test]
fn owned_values_are_equal_by_their_type_not_their_words() {
    let start = live_objects();
    let ty = Ty::Str;
    let a = Owned::new(vec![str_new("same")], type_info(&ty));
    let b = Owned::new(vec![str_new("same")], type_info(&ty));
    let c = Owned::new(vec![str_new("other")], type_info(&ty));
    assert_ne!(a.words(), b.words(), "two strings are two objects");
    assert!(a == b);
    assert!(a != c);
    let ints = Ty::Int;
    assert!(Owned::new(vec![5], type_info(&ints)) == Owned::new(vec![5], type_info(&ints)));
    drop((a, b, c));
    assert_eq!(live_objects(), start);
}

#[test]
fn a_closure_keeps_its_instance_and_its_environment_apart() {
    // The instance word is not part of the environment: the captured string is the only part.
    let start = live_objects();
    let c = crate::closure_with_instance(7, 42, vec![str_part()], &[str_new("env")]);
    // SAFETY: the closure object is owned by us and released once.
    unsafe {
        assert_eq!(crate::closure_func(c), 7);
        assert_eq!(crate::closure_instance(c), 42);
        assert_eq!(crate::closure_env(c).len(), 1);
        release(c);
    }
    assert_eq!(live_objects(), start);
    // A built-in has no instance.
    let b = closure_new(1 << 40, Vec::new(), &[]);
    // SAFETY: as above.
    unsafe {
        assert_eq!(crate::closure_instance(b), crate::NO_INSTANCE);
        release(b);
    }
}

#[test]
fn allocations_counts_every_new_object_and_never_goes_down() {
    let before = allocations();
    let p = str_new("a");
    let q = str_new("b");
    assert_eq!(allocations(), before + 2, "each new object is one allocation");
    // SAFETY: `p` and `q` are owned by us and released once each.
    unsafe {
        release(p);
        release(q);
    }
    assert_eq!(allocations(), before + 2, "releasing does not count as an allocation");
}

#[test]
fn live_objects_total_sees_objects_of_other_threads() {
    // The worker allocates and frees its own objects (a heap object is freed on the thread that allocated it).
    let (held_tx, held_rx) = std::sync::mpsc::channel::<()>();
    let (report_tx, report_rx) = std::sync::mpsc::channel::<usize>();
    let worker = std::thread::spawn(move || {
        let held: Vec<u64> = (0..3).map(|i| str_new(&i.to_string())).collect();
        report_tx.send(live_objects()).expect("the main thread waits for the report");
        held_rx.recv().expect("the main thread says when to free");
        for p in held {
            // SAFETY: each pointer is owned by this thread (from `str_new`) and released once.
            unsafe { release(p) };
        }
    });
    let local = report_rx.recv().expect("the worker reports its live objects");
    // Other tests run in parallel and may free their own objects, so only the lower bound is exact here: the
    // three objects of the worker are alive in the total.
    assert_eq!(local, 3, "the worker's own count");
    assert!(live_objects_total() >= 3, "the worker's objects are counted globally");
    held_tx.send(()).expect("the worker waits for the signal");
    worker.join().expect("the worker finishes");
}

#[test]
fn objects_a_thread_gives_up_are_counted_by_the_thread_that_takes_them_over() {
    let start = live_objects();
    let (p, given) = std::thread::spawn(|| {
        let p = str_new("made on another thread");
        (p, give_up_live())
    })
    .join()
    .expect("the thread finishes");
    assert_eq!(given, 1, "the thread gives up its one object");
    assert_eq!(live_objects(), start, "the count of this thread does not see it");
    take_over_live(given);
    assert_eq!(live_objects(), start + 1, "the thread that takes it over counts it");
    // SAFETY: `p` is a string object of this runtime, owned by us and released once.
    unsafe { release(p) };
    assert_eq!(live_objects(), start, "freeing it here takes the count away again");
}
