//! The `std/array` natives on the runtime layout (ADR 0036, "Natives (M3-05)"). `slice` panics (E0503) out of range;
//! `sort_by` calls the comparison closure through the callback of `RtCtx` (`call_closure`).

use kachel_sema::Ty;
use kachel_std::ArrayOp;

use crate::heap::{array_len, array_new, array_words};
use crate::natives::{copy_retained, in_slice_range, put_words};
use crate::typeinfo::{type_info, TypeInfo};
use crate::{call_closure, NativeFn, RtCtx, OK, PANIC};

/// The native of an `std/array` operation.
pub fn array_fn(op: ArrayOp) -> NativeFn {
    match op {
        ArrayOp::Slice => slice,
        ArrayOp::SortBy => sort_by,
    }
}

/// `forall a. fn([a], int, int) -> [a]`: the elements from `start` up to `end`; panics (E0503) out of range.
unsafe extern "C" fn slice(ctx: *mut RtCtx, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let a: &TypeInfo = *tys;
    let (words, mask) = (a.layout().words(), a.layout().ptrs());
    let array = *args;
    let (start, end) = (*args.add(1) as i64, *args.add(2) as i64);
    let len = array_len(array);
    if !in_slice_range(start, end, len) {
        return (*ctx).raise("E0503", format!("slice {start}..{end} out of bounds for length {len}"));
    }
    let (start, end) = (start as usize, end as usize);
    let items = copy_retained(&array_words(array)[start * words..end * words], mask);
    put_words(ret, &[array_new(a.ty().clone(), mask.to_vec(), end - start, items)]);
    OK
}

/// `forall a. fn([a], fn(a, a) -> bool) -> [a]`: a stable bottom-up merge sort ordered by the function `less` (a strict
/// less-than). The comparisons are the interpreter's: the right element goes first only when `less` says so. A panic
/// in `less` stops the sort and is returned as it is.
unsafe extern "C" fn sort_by(ctx: *mut RtCtx, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let a: &'static TypeInfo = *tys;
    let (words, mask) = (a.layout().words(), a.layout().ptrs());
    let array = *args;
    let less = *args.add(1);
    let len = array_len(array);
    let all = array_words(array);
    let elems: Vec<&[u64]> = (0..len).map(|i| &all[i * words..(i + 1) * words]).collect();
    let sig = [a, a, type_info(&Ty::Bool)];

    let mut src: Vec<usize> = (0..len).collect();
    let mut width = 1;
    while width < len {
        let mut dst = Vec::with_capacity(len);
        let mut lo = 0;
        while lo < len {
            let mid = (lo + width).min(len);
            let hi = (lo + 2 * width).min(len);
            let (mut left, mut right) = (lo, mid);
            while left < mid && right < hi {
                let mut pair = Vec::with_capacity(2 * words);
                pair.extend_from_slice(elems[src[right]]);
                pair.extend_from_slice(elems[src[left]]);
                let mut result = [0u64; 1];
                if call_closure(ctx, less, &sig, &pair, &mut result) != OK {
                    return PANIC;
                }
                if result[0] != 0 {
                    dst.push(src[right]);
                    right += 1;
                } else {
                    dst.push(src[left]);
                    left += 1;
                }
            }
            dst.extend_from_slice(&src[left..mid]);
            dst.extend_from_slice(&src[right..hi]);
            lo = hi;
        }
        src = dst;
        width *= 2;
    }

    let mut items = Vec::with_capacity(len * words);
    for i in src {
        items.extend(copy_retained(elems[i], mask));
    }
    put_words(ret, &[array_new(a.ty().clone(), mask.to_vec(), len, items)]);
    OK
}
