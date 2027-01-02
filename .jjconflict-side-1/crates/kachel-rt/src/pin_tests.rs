//! Closure pins (ADR 0053, point 7) and the walker that finds the closures of a value.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use kachel_sema::Ty;

use crate::heap::{release, retain, str_new};
use crate::pin::{closure_pin, closure_pinned, for_each_closure, holds_closure};
use crate::typeinfo::type_info;
use crate::{array_new, closure_new, Owned, Part};

/// A token that records when it is dropped.
struct Probe(Arc<AtomicBool>);

impl Drop for Probe {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

fn fn_int() -> Ty {
    Ty::Fn(Vec::new(), Box::new(Ty::Int))
}

#[test]
fn a_pinned_closure_drops_its_token_when_it_is_released() {
    let dropped = Arc::new(AtomicBool::new(false));
    let c = closure_new(4, Vec::new(), &[]);
    closure_pin(c, Box::new(Probe(dropped.clone())));
    assert!(closure_pinned(c));
    // SAFETY: `c` is a closure object we own; the extra reference is released before the last one.
    unsafe {
        retain(c);
        release(c);
        assert!(!dropped.load(Ordering::SeqCst), "the closure is still alive: its token stays");
        release(c);
    }
    assert!(dropped.load(Ordering::SeqCst), "the release of the closure drops its token");
    assert!(!closure_pinned(c));
}

#[test]
fn a_closure_with_no_pins_releases_as_before() {
    let c = closure_new(4, Vec::new(), &[]);
    assert!(!closure_pinned(c));
    // SAFETY: `c` is a closure object we own and release once.
    unsafe { release(c) };
}

#[test]
fn the_walker_finds_closures_nested_in_records_and_environments_once_each() {
    // The inner closure is in the environment of the outer one; the outer one is in the tuple twice (retained once more).
    let inner = closure_new(1, Vec::new(), &[]);
    let fn_part: Part = (fn_int(), vec![true]);
    let outer = closure_new(2, vec![fn_part], &[inner]);
    // SAFETY: `outer` is ours; the second tuple slot takes its own reference.
    unsafe { retain(outer) };
    let ty = Ty::Tuple(vec![fn_int(), Ty::Int, fn_int()]);
    let words = [outer, 7, outer];
    let info = type_info(&ty);
    let mut seen = Vec::new();
    // SAFETY: `words` are the live words of a value of type `ty`.
    unsafe { for_each_closure(&words, info, |p| seen.push(p)) };
    seen.sort_unstable();
    let mut expected = vec![outer, inner];
    expected.sort_unstable();
    assert_eq!(seen, expected, "each closure object is visited once, the nested one too");
    // SAFETY: the references taken above are released once each.
    unsafe {
        release(outer);
        release(outer);
    }
}

#[test]
fn the_walker_goes_through_strings_and_skips_them() {
    let s = str_new("text");
    let ty = Ty::Tuple(vec![Ty::Str, Ty::Int]);
    let mut seen = 0;
    // SAFETY: `s` is a live string, the first word of a value of type `ty`.
    unsafe { for_each_closure(&[s, 3], type_info(&ty), |_| seen += 1) };
    assert_eq!(seen, 0);
    // SAFETY: `s` is ours and released once.
    unsafe { release(s) };
}

#[test]
fn a_value_holds_a_closure_by_its_content_and_not_by_its_type() {
    let info = type_info(&Ty::Array(Box::new(fn_int())));
    let empty = Owned::new(vec![array_new(fn_int(), vec![true], 0, Vec::new())], info);
    assert!(!holds_closure(&empty), "an empty array of functions holds none");
    let full = Owned::new(vec![array_new(fn_int(), vec![true], 1, vec![closure_new(1, Vec::new(), &[])])], info);
    assert!(holds_closure(&full), "an array with a function in it holds one");
}
