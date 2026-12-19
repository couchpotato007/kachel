//! Natives called directly with runtime words (ADR 0036, "Natives (M3-05)"): no interpreter, no callback.

use std::ptr;

use kachel_sema::{Builtin, Ty};

use super::builtin_fn;
use crate::typeinfo::{type_info, Installed};
use crate::{array_new, live_objects, Layout, NativeFn, Owned, RtCtx, TypeInfo, OK};

/// Calls `native` with the type arguments `tys`, the words of its parameters `args`, and room for `ret_words` result
/// words. Returns the return code and the result words.
fn call(native: NativeFn, tys: &[&'static TypeInfo], args: &[u64], ret_words: usize) -> (u32, Vec<u64>) {
    let mut ctx = RtCtx::default();
    let mut ret = vec![0u64; ret_words];
    let tys_ptr = if tys.is_empty() { ptr::null() } else { tys.as_ptr() };
    // SAFETY: the context is a fresh `RtCtx`; `tys` has the entries the native reads; `args` and `ret` have the words
    // of the native's signature (each test builds them so).
    let code = unsafe { native(&mut ctx, tys_ptr, args.as_ptr(), ret.as_mut_ptr()) };
    (code, ret)
}

#[test]
fn len_counts_the_elements_of_an_array() {
    let start = live_objects();
    {
        let len = builtin_fn(Builtin::Len).expect("len is a native");
        let ints = Ty::Array(Box::new(Ty::Int));
        let elem = type_info(&Ty::Int);
        let array = Owned::new(vec![array_new(Ty::Int, vec![false], 3, vec![1, 2, 3])], Layout::of(&ints, &Installed));
        let (code, ret) = call(len, &[elem], array.words(), 1);
        assert_eq!(code, OK);
        assert_eq!(ret, vec![3]);

        let empty = Owned::new(vec![array_new(Ty::Int, vec![false], 0, vec![])], Layout::of(&ints, &Installed));
        let (_, ret) = call(len, &[elem], empty.words(), 1);
        assert_eq!(ret, vec![0]);
    }
    assert_eq!(live_objects(), start);
}
