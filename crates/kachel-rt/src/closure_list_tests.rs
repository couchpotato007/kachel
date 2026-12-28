//! The list of live closures of a thread (#277): kept only while tracking is on, for a change of the running shell.

use crate::heap::closures;
use crate::typeinfo::type_info;
use crate::{closure_new, release};
use kachel_sema::Ty;

#[test]
fn a_made_closure_is_listed_until_it_is_freed() {
    closures::track(true);
    // SAFETY: the closure is released once, below, and nothing else refers to it.
    unsafe {
        let p = closure_new(7, Vec::new(), &[]);
        assert!(closures::live().iter().any(|(q, _)| *q == p), "the made closure is listed");
        release(p);
        assert!(!closures::live().iter().any(|(q, _)| *q == p), "the freed closure is no longer listed");
    }
    closures::track(false);
}

#[test]
fn closures_are_not_listed_while_tracking_is_off() {
    closures::track(false);
    // SAFETY: released once, below.
    unsafe {
        let p = closure_new(7, Vec::new(), &[]);
        assert!(closures::live().is_empty(), "nothing is listed without tracking");
        release(p);
    }
}

#[test]
fn turning_tracking_off_empties_the_list_and_frees_still_work() {
    closures::track(true);
    // SAFETY: each closure is released once; the second one is made after tracking went off.
    unsafe {
        let p = closure_new(7, Vec::new(), &[]);
        closures::track(false);
        assert!(closures::live().is_empty(), "turning tracking off empties the list");
        let q = closure_new(8, Vec::new(), &[]);
        assert!(closures::live().is_empty(), "a closure made while off is not listed");
        release(q);
        release(p);
    }
}

#[test]
fn a_builtin_closure_entry_has_the_type_of_the_builtin() {
    closures::track(true);
    let info = type_info(&Ty::Int);
    // SAFETY: released once, below.
    unsafe {
        let p = closure_new(7, Vec::new(), &[]);
        closures::note_type(p, info);
        let entry = closures::live().into_iter().find(|(q, _)| *q == p).expect("the closure is listed");
        assert!(std::ptr::eq(entry.1.expect("a built-in has a type"), info));
        release(p);
    }
    closures::track(false);
}
