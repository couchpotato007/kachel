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

/// An owned string object holding `text`.
fn string(text: &str) -> Owned {
    Owned::new(vec![str_new(text)], Layout::of(&Ty::Str, &Installed))
}

/// The strings of an array of strings that a native returned, released afterwards.
fn strings_of(p: u64) -> Vec<String> {
    let owned = Owned::new(vec![p], Layout::of(&Ty::Array(Box::new(Ty::Str)), &Installed));
    // SAFETY: `p` is the array the native returned, live until `owned` is dropped; its elements are string objects.
    let items = unsafe {
        let parts = crate::array_words(p);
        (0..crate::array_len(p)).map(|i| crate::str_get(parts[i]).to_string()).collect()
    };
    drop(owned);
    items
}

#[test]
fn str_natives_count_scalar_values() {
    use kachel_std::StrOp;

    use super::str::str_fn;

    let start = live_objects();
    {
        let text = string("héllo");
        let (_, ret) = call(str_fn(StrOp::Len), &[], text.words(), 1);
        assert_eq!(ret, vec![5]);

        let needle = string("l");
        let (_, ret) = call(str_fn(StrOp::FindAt), &[], &[text.words()[0], needle.words()[0]], 1);
        assert_eq!(ret[0] as i64, 2, "the index counts scalar values, not bytes");
        let absent = string("z");
        let (_, ret) = call(str_fn(StrOp::FindAt), &[], &[text.words()[0], absent.words()[0]], 1);
        assert_eq!(ret[0] as i64, -1);
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn slice_panics_out_of_range_and_cuts_by_scalar_values() {
    use kachel_std::StrOp;

    use super::str::str_fn;

    let start = live_objects();
    {
        let text = string("héllo");
        let slice = str_fn(StrOp::Slice);
        let mut ret = [0u64; 1];
        let mut ctx = RtCtx::default();
        let args = [text.words()[0], 1, 3];
        // SAFETY: a fresh context, the string and two indexes as arguments, room for one word of result.
        let code = unsafe { slice(&mut ctx, ptr::null(), args.as_ptr(), ret.as_mut_ptr()) };
        assert_eq!(code, OK);
        assert_eq!(strings_of_one(ret[0]), "él");

        let mut ctx = RtCtx::default();
        let args = [text.words()[0], 1, 9];
        // SAFETY: as above.
        let code = unsafe { slice(&mut ctx, ptr::null(), args.as_ptr(), ret.as_mut_ptr()) };
        assert_eq!(code, crate::PANIC);
        let panic = ctx.panic.expect("slice raised a panic");
        assert_eq!((panic.code, panic.message.as_str()), ("E0503", "slice 1..9 out of bounds for length 5"));
    }
    assert_eq!(live_objects(), start);
}

/// The text of one string object that a native returned, released afterwards.
fn strings_of_one(p: u64) -> String {
    let owned = Owned::new(vec![p], Layout::of(&Ty::Str, &Installed));
    // SAFETY: `p` is the string the native returned, live until `owned` is dropped.
    let text = unsafe { crate::str_get(p) }.to_string();
    drop(owned);
    text
}

#[test]
fn split_join_and_parse_follow_the_std_str_rules() {
    use kachel_std::StrOp;

    use super::str::str_fn;

    let start = live_objects();
    {
        let text = string("a,b,,c");
        let sep = string(",");
        let (_, ret) = call(str_fn(StrOp::Split), &[], &[text.words()[0], sep.words()[0]], 1);
        assert_eq!(strings_of(ret[0]), vec!["a", "b", "", "c"]);

        let parts = Owned::new(
            vec![array_new(Ty::Str, vec![true], 2, vec![str_new("a"), str_new("b")])],
            Layout::of(&Ty::Array(Box::new(Ty::Str)), &Installed),
        );
        let dash = string("-");
        let (_, ret) = call(str_fn(StrOp::Join), &[], &[parts.words()[0], dash.words()[0]], 1);
        assert_eq!(strings_of_one(ret[0]), "a-b");

        let number = string("-42");
        let (_, ret) = call(str_fn(StrOp::ParseInt), &[], number.words(), 2);
        assert_eq!(ret, vec![1, (-42i64) as u64]);
        let word = string("x");
        let (_, ret) = call(str_fn(StrOp::ParseInt), &[], word.words(), 2);
        assert_eq!(ret, vec![0, 0]);
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn repeat_panics_when_the_result_is_too_large() {
    use kachel_std::StrOp;

    use super::str::str_fn;

    let text = string("ab");
    let mut ctx = RtCtx::default();
    let mut ret = [0u64; 1];
    let args = [text.words()[0], (isize::MAX / 2 + 1) as u64];
    // SAFETY: a fresh context, the string and a count as arguments, room for one word of result.
    let code = unsafe { str_fn(StrOp::Repeat)(&mut ctx, ptr::null(), args.as_ptr(), ret.as_mut_ptr()) };
    assert_eq!(code, crate::PANIC);
    let panic = ctx.panic.expect("repeat raised a panic");
    assert_eq!(panic.code, "E0501");
}

/// A comparison closure for the tests: its two arguments are ints, and it says whether the first is less.
unsafe extern "C" fn less_ints(
    _ctx: *mut RtCtx,
    _closure: u64,
    _tys: *const &'static TypeInfo,
    args: *const u64,
    ret: *mut u64,
) -> u32 {
    *ret = u64::from((*args as i64) < (*args.add(1) as i64));
    OK
}

#[test]
fn slice_and_sort_by_on_arrays() {
    use kachel_std::ArrayOp;

    use super::array::array_fn;

    let start = live_objects();
    {
        let ints = Ty::Array(Box::new(Ty::Int));
        let xs = Owned::new(vec![array_new(Ty::Int, vec![false], 4, vec![4, 1, 3, 2])], Layout::of(&ints, &Installed));
        let (code, ret) = call(array_fn(ArrayOp::Slice), &[type_info(&Ty::Int)], &[xs.words()[0], 1, 3], 1);
        assert_eq!(code, OK);
        assert_eq!(ints_of(ret[0]), vec![1, 3]);

        // The closure is reached through the callback of the context, which compares the ints.
        let mut ctx = RtCtx { call: Some(less_ints), ..RtCtx::default() };
        let mut ret = [0u64; 1];
        let args = [xs.words()[0], 0];
        let tys = [type_info(&Ty::Int)];
        // SAFETY: a context with the callback, one type argument, the array and a closure word (the callback ignores
        // it), room for one word of result.
        let code = unsafe { array_fn(ArrayOp::SortBy)(&mut ctx, tys.as_ptr(), args.as_ptr(), ret.as_mut_ptr()) };
        assert_eq!(code, OK);
        assert_eq!(ints_of(ret[0]), vec![1, 2, 3, 4]);
    }
    assert_eq!(live_objects(), start);
}

#[test]
fn map_operations_keep_insertion_order() {
    use kachel_std::MapOp;

    use super::map::map_fn;

    let start = live_objects();
    {
        let map_ty = Ty::Map(Box::new(Ty::Int), Box::new(Ty::Int));
        let tys = [type_info(&Ty::Int), type_info(&Ty::Int)];
        let adopt = |ret: Vec<u64>| Owned::new(ret, Layout::of(&map_ty, &Installed));

        let (_, ret) = call(map_fn(MapOp::New), &tys, &[], 1);
        let empty = adopt(ret);
        let (_, ret) = call(map_fn(MapOp::Insert), &tys, &[empty.words()[0], 1, 10], 1);
        let one = adopt(ret);
        let (_, ret) = call(map_fn(MapOp::Insert), &tys, &[one.words()[0], 2, 20], 1);
        let two = adopt(ret);
        // An existing key keeps its place and gets the new value.
        let (_, ret) = call(map_fn(MapOp::Insert), &tys, &[two.words()[0], 1, 11], 1);
        let three = adopt(ret);

        let (_, ret) = call(map_fn(MapOp::Keys), &tys, three.words(), 1);
        assert_eq!(ints_of(ret[0]), vec![1, 2]);
        let (_, ret) = call(map_fn(MapOp::Values), &tys, three.words(), 1);
        assert_eq!(ints_of(ret[0]), vec![11, 20]);
        let (_, ret) = call(map_fn(MapOp::Len), &tys, three.words(), 1);
        assert_eq!(ret, vec![2]);

        let (_, ret) = call(map_fn(MapOp::Has), &tys, &[three.words()[0], 2], 1);
        assert_eq!(ret, vec![1]);
        let (_, ret) = call(map_fn(MapOp::Has), &tys, &[three.words()[0], 5], 1);
        assert_eq!(ret, vec![0]);
        let (_, ret) = call(map_fn(MapOp::Fetch), &tys, &[three.words()[0], 2], 1);
        assert_eq!(ret, vec![20]);

        // Removing keeps the order of the others.
        let (_, ret) = call(map_fn(MapOp::Remove), &tys, &[three.words()[0], 1], 1);
        let without_one = adopt(ret);
        let (_, ret) = call(map_fn(MapOp::Keys), &tys, without_one.words(), 1);
        assert_eq!(ints_of(ret[0]), vec![2]);

        // `from` takes pairs in order; a later pair replaces the value of an earlier key.
        let pair = Ty::Tuple(vec![Ty::Int, Ty::Int]);
        let pairs = Owned::new(
            vec![array_new(pair.clone(), vec![false, false], 3, vec![1, 5, 1, 6, 2, 7])],
            Layout::of(&Ty::Array(Box::new(pair)), &Installed),
        );
        let (_, ret) = call(map_fn(MapOp::From), &tys, pairs.words(), 1);
        let from_pairs = adopt(ret);
        let (_, ret) = call(map_fn(MapOp::Values), &tys, from_pairs.words(), 1);
        assert_eq!(ints_of(ret[0]), vec![6, 7]);
    }
    assert_eq!(live_objects(), start);
}
