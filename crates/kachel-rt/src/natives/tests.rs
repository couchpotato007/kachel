//! Natives called directly with runtime words (ADR 0036, "Natives (M3-05)"): no interpreter, no callback.

use std::ptr;

use kachel_sema::{Builtin, Ty};

use super::builtin_fn;
use crate::typeinfo::{type_info, Installed};
use crate::{array_new, live_objects, str_new, Layout, NativeFn, Owned, RtCtx, TypeInfo, OK};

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

#[test]
fn float_functions_compute_what_the_rust_methods_do() {
    use kachel_std::FloatOp;

    use super::math::float_fn;

    let bits = |x: f64| x.to_bits();
    let (code, ret) = call(float_fn(FloatOp::Sqrt), &[], &[bits(9.0)], 1);
    assert_eq!((code, f64::from_bits(ret[0])), (OK, 3.0));

    let (_, ret) = call(float_fn(FloatOp::Pow), &[], &[bits(2.0), bits(10.0)], 1);
    assert_eq!(f64::from_bits(ret[0]), 1024.0);

    // `atan2(y, x)`: the first argument is y.
    let (_, ret) = call(float_fn(FloatOp::Atan2), &[], &[bits(1.0), bits(0.0)], 1);
    assert_eq!(f64::from_bits(ret[0]), std::f64::consts::FRAC_PI_2);

    let (_, ret) = call(float_fn(FloatOp::Round), &[], &[bits(-2.5)], 1);
    assert_eq!(f64::from_bits(ret[0]), -3.0);
}

#[test]
fn math_predicates_and_wrapping_integers() {
    use kachel_std::MathOp;

    use super::math::math_fn;

    let (_, ret) = call(math_fn(MathOp::IsNan), &[], &[f64::NAN.to_bits()], 1);
    assert_eq!(ret, vec![1]);
    let (_, ret) = call(math_fn(MathOp::IsFinite), &[], &[f64::INFINITY.to_bits()], 1);
    assert_eq!(ret, vec![0]);

    let (_, ret) = call(math_fn(MathOp::WrappingAdd), &[], &[i64::MAX as u64, 1], 1);
    assert_eq!(ret, vec![i64::MIN as u64]);
    let (_, ret) = call(math_fn(MathOp::WrappingSub), &[], &[i64::MIN as u64, 1], 1);
    assert_eq!(ret, vec![i64::MAX as u64]);
    let (_, ret) = call(math_fn(MathOp::WrappingMul), &[], &[(1i64 << 62) as u64, 4], 1);
    assert_eq!(ret, vec![0]);
}

/// The text of a string object that a native returned, released afterwards.
fn text_of(p: u64) -> String {
    let owned = Owned::new(vec![p], Layout::of(&Ty::Str, &Installed));
    // SAFETY: `p` is the string the native returned, live until `owned` is dropped.
    let text = unsafe { crate::str_get(p) }.to_string();
    drop(owned);
    text
}

/// The int elements of an array that a native returned, released afterwards.
fn ints_of(p: u64) -> Vec<i64> {
    let owned = Owned::new(vec![p], Layout::of(&Ty::Array(Box::new(Ty::Int)), &Installed));
    // SAFETY: `p` is the array the native returned, live until `owned` is dropped.
    let items = unsafe { crate::array_words(p) }.iter().map(|w| *w as i64).collect();
    drop(owned);
    items
}

#[test]
fn show_writes_the_text_of_its_argument() {
    let start = live_objects();
    {
        let show = builtin_fn(Builtin::Show).expect("show is a native");
        let (code, ret) = call(show, &[type_info(&Ty::Int)], &[(-3i64) as u64], 1);
        assert_eq!(code, OK);
        assert_eq!(text_of(ret[0]), "-3");

        let text = str_new("a\"b");
        let arg = Owned::new(vec![text], Layout::of(&Ty::Str, &Installed));
        let (_, ret) = call(show, &[type_info(&Ty::Str)], arg.words(), 1);
        assert_eq!(text_of(ret[0]), "a\"b", "a top-level string is written as it is");
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn int_truncates_and_panics_out_of_range() {
    let int = builtin_fn(Builtin::Int).expect("int is a native");
    let (code, ret) = call(int, &[], &[(-2.7f64).to_bits()], 1);
    assert_eq!((code, ret[0] as i64), (OK, -2));

    let mut ctx = RtCtx::default();
    let mut ret = [0u64; 1];
    let arg = [f64::NAN.to_bits()];
    // SAFETY: a fresh context, one float argument, and room for one word of result.
    let code = unsafe { int(&mut ctx, ptr::null(), arg.as_ptr(), ret.as_mut_ptr()) };
    assert_eq!(code, crate::PANIC);
    let panic = ctx.panic.expect("the native raised a panic");
    assert_eq!((panic.code, panic.message.as_str()), ("E0507", "cannot convert NaN to int"));
}

#[test]
fn float_converts_ints_lengths_and_durations() {
    let float = builtin_fn(Builtin::Float).expect("float is a native");
    let (_, ret) = call(float, &[type_info(&Ty::Int)], &[3u64], 1);
    assert_eq!(f64::from_bits(ret[0]), 3.0);
    let (_, ret) = call(float, &[type_info(&Ty::Duration)], &[1500u64], 1);
    assert_eq!(f64::from_bits(ret[0]), 1500.0);
    let (_, ret) = call(float, &[type_info(&Ty::Length)], &[2.5f64.to_bits()], 1);
    assert_eq!(f64::from_bits(ret[0]), 2.5);
}

#[test]
fn append_adds_at_the_end_and_range_keeps_its_bounds() {
    let start = live_objects();
    {
        let append = builtin_fn(Builtin::Append).expect("append is a native");
        let ints = Ty::Array(Box::new(Ty::Int));
        let xs = Owned::new(vec![array_new(Ty::Int, vec![false], 2, vec![1, 2])], Layout::of(&ints, &Installed));
        let (code, ret) = call(append, &[type_info(&Ty::Int)], &[xs.words()[0], 3], 1);
        assert_eq!(code, OK);
        assert_eq!(ints_of(ret[0]), vec![1, 2, 3]);
        // The argument is borrowed: it still holds its two elements.
        assert_eq!(unsafe { crate::array_len(xs.words()[0]) }, 2);

        let range = builtin_fn(Builtin::Range).expect("range is a native");
        let (_, ret) = call(range, &[], &[2, 5], 2);
        assert_eq!(ret, vec![2, 5]);
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn sort_orders_ints_and_min_max_pick_one_argument() {
    let start = live_objects();
    {
        let sort = builtin_fn(Builtin::Sort).expect("sort is a native");
        let ints = Ty::Array(Box::new(Ty::Int));
        let xs = Owned::new(vec![array_new(Ty::Int, vec![false], 3, vec![3, 1, 2])], Layout::of(&ints, &Installed));
        let (_, ret) = call(sort, &[type_info(&Ty::Int)], xs.words(), 1);
        assert_eq!(ints_of(ret[0]), vec![1, 2, 3]);

        let int = type_info(&Ty::Int);
        let min = builtin_fn(Builtin::Min).expect("min is a native");
        let max = builtin_fn(Builtin::Max).expect("max is a native");
        let (_, ret) = call(min, &[int], &[(-4i64) as u64, 7], 1);
        assert_eq!(ret[0] as i64, -4);
        let (_, ret) = call(max, &[int], &[(-4i64) as u64, 7], 1);
        assert_eq!(ret[0] as i64, 7);
    }
    assert_eq!(live_objects(), start);
}
