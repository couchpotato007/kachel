//! The built-in functions on the runtime layout (ADR 0036, "Natives (M3-05)"). A built-in whose signature has type variables
//! takes them in `tys`, in the order of the signature. `print`, `assert` and `panic` stay in the backends.

use kachel_sema::{Builtin, Ty};

use crate::heap::{array_len, array_new, array_words, str_new};
use crate::natives::{copy_retained, put_words};
use crate::typeinfo::TypeInfo;
use crate::value_ops::{order, show};
use crate::{NativeFn, RtCtx, OK};

/// The native of a built-in, or `None` for the ones the backends run (`print`, `assert`, `panic`).
pub fn builtin_fn(builtin: Builtin) -> Option<NativeFn> {
    match builtin {
        Builtin::Len => Some(len),
        Builtin::Show => Some(show_native),
        Builtin::Int => Some(int),
        Builtin::Float => Some(float),
        Builtin::Px => Some(px),
        Builtin::Ms => Some(ms),
        Builtin::Append => Some(append),
        Builtin::Range => Some(range),
        Builtin::Sort => Some(sort),
        Builtin::Min => Some(min),
        Builtin::Max => Some(max),
        // The makers `vec2`, `vec3` and `vec4` are built by the backends from their arguments (`Expr::Vector`).
        Builtin::Print | Builtin::Assert | Builtin::Panic | Builtin::Vec2 | Builtin::Vec3 | Builtin::Vec4 => None,
    }
}

/// The words of `n` words of the arguments, from word `from` (each argument takes as many words as its type).
///
/// # Safety
/// `args` points to the argument words, with at least `from + n` of them.
unsafe fn words_at<'a>(args: *const u64, from: usize, n: usize) -> &'a [u64] {
    std::slice::from_raw_parts(args.add(from), n)
}

/// `forall a. fn([a]) -> int`: the number of elements of the array in `args[0]`.
unsafe extern "C" fn len(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    *ret = array_len(*args) as u64;
    OK
}

/// `forall a. fn(a) -> string`: the text of the value in `args`, as `show` gives it.
unsafe extern "C" fn show_native(
    _ctx: *mut RtCtx,
    tys: *const &'static TypeInfo,
    args: *const u64,
    ret: *mut u64,
) -> u32 {
    let a: &TypeInfo = *tys;
    let words = words_at(args, 0, a.layout().words());
    *ret = str_new(&show(a.ty(), words));
    OK
}

/// `fn(float) -> int`: truncates toward zero; panics (E0507) on NaN and on a value outside the range of int.
unsafe extern "C" fn int(ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let x = f64::from_bits(*args);
    if x.is_nan() {
        return (*ctx).raise("E0507", "cannot convert NaN to int");
    }
    // The bounds are the powers of two that i64 cannot reach: values in [-2^63, 2^63) fit.
    if !(-9.223_372_036_854_776e18..9.223_372_036_854_776e18).contains(&x) {
        return (*ctx).raise("E0507", "float out of int range");
    }
    *ret = (x as i64) as u64;
    OK
}

/// `forall a where conv a. fn(a) -> float`: an int, a `Length` or a `Duration` as a float.
unsafe extern "C" fn float(_ctx: *mut RtCtx, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let x = match (*tys).ty() {
        Ty::Int | Ty::Duration => *args as i64 as f64,
        Ty::Length => f64::from_bits(*args),
        other => panic!("kachel-rt: float of {other} is not a conversion"),
    };
    *ret = x.to_bits();
    OK
}

/// `fn(float) -> Length`: the same float, in pixels.
unsafe extern "C" fn px(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    *ret = *args;
    OK
}

/// `fn(int) -> Duration`: the same int, in milliseconds.
unsafe extern "C" fn ms(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    *ret = *args;
    OK
}

/// `forall a. fn([a], a) -> [a]`: a new array with the value added at the end. The arrays it reads are borrowed, so it
/// copies the elements and retains the ones that are heap pointers.
unsafe extern "C" fn append(_ctx: *mut RtCtx, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let a: &TypeInfo = *tys;
    let (words, mask) = (a.layout().words(), a.layout().ptrs());
    let array = *args;
    let len = array_len(array);
    let mut items = copy_retained(array_words(array), mask);
    items.extend(copy_retained(words_at(args, 1, words), mask));
    *ret = array_new(a.ty().clone(), mask.to_vec(), len + 1, items);
    OK
}

/// `fn(int, int) -> Range`: the integers from the first up to, not including, the second.
unsafe extern "C" fn range(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    put_words(ret, &[*args, *args.add(1)]);
    OK
}

/// `forall a where ord a. fn([a]) -> [a]`: the elements in ascending order; the sort is stable (SPEC 6.5).
unsafe extern "C" fn sort(_ctx: *mut RtCtx, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let a: &TypeInfo = *tys;
    let (words, mask) = (a.layout().words(), a.layout().ptrs());
    let array = *args;
    let len = array_len(array);
    let all = array_words(array);
    let elems: Vec<&[u64]> = (0..len).map(|i| &all[i * words..(i + 1) * words]).collect();
    let mut sorted: Vec<usize> = (0..len).collect();
    sorted.sort_by(|&i, &j| order(a.ty(), elems[i], elems[j]));
    let mut items = Vec::with_capacity(len * words);
    for i in sorted {
        items.extend(copy_retained(elems[i], mask));
    }
    *ret = array_new(a.ty().clone(), mask.to_vec(), len, items);
    OK
}

/// `forall a where ord a. fn(a, a) -> a`: the smaller of two values, the first one if equal.
unsafe extern "C" fn min(ctx: *mut RtCtx, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    choose(ctx, tys, args, ret, true)
}

/// `forall a where ord a. fn(a, a) -> a`: the greater of two values, the first one if equal.
unsafe extern "C" fn max(ctx: *mut RtCtx, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    choose(ctx, tys, args, ret, false)
}

/// The smaller (`min`) or the greater (`max`) of the two arguments; on equal values the first is kept.
unsafe fn choose(
    _ctx: *mut RtCtx,
    tys: *const &'static TypeInfo,
    args: *const u64,
    ret: *mut u64,
    smaller: bool,
) -> u32 {
    let a: &TypeInfo = *tys;
    let (words, mask) = (a.layout().words(), a.layout().ptrs());
    let (first, second) = (words_at(args, 0, words), words_at(args, words, words));
    let take_second = if smaller { order(a.ty(), second, first).is_lt() } else { order(a.ty(), first, second).is_lt() };
    let chosen = if take_second { second } else { first };
    put_words(ret, &copy_retained(chosen, mask));
    OK
}
