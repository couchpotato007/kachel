//! The native of `std/fuzzy` (#284, ADR 0112): converts the runtime values to the arguments of `fuzzy::rank` and its
//! result back. The matching itself is in `fuzzy.rs`, without runtime types.

use kachel_sema::Ty;
use kachel_std::FuzzyOp;

use super::re::{inside, unalias};
use crate::fuzzy::rank;
use crate::heap::{array_len, array_new, array_words, str_get};
use crate::natives::put_words;
use crate::typeinfo::{type_info, TypeInfo};
use crate::{NativeFn, RtCtx, OK};

/// The native of a `std/fuzzy` operation.
pub fn fuzzy_fn(op: FuzzyOp) -> NativeFn {
    match op {
        FuzzyOp::Rank => rank_native,
    }
}

/// `rank(query: string, texts: [[string]]): [(int, int, [[int]])]`. The result's tuples hold the index, the score and
/// the positions per text: each positions value is an array of arrays of ints.
unsafe extern "C" fn rank_native(
    _ctx: *mut RtCtx,
    tys: *const &'static TypeInfo,
    args: *const u64,
    ret: *mut u64,
) -> u32 {
    let result: &TypeInfo = *tys;
    let tuple_ty = inside(result.ty()).clone();
    let tuple_mask = type_info(&tuple_ty).layout().ptrs().to_vec();
    let Ty::Tuple(items) = unalias(&tuple_ty) else {
        panic!("kachel-rt: std/fuzzy rank returns tuples, not {tuple_ty:?}");
    };
    assert_eq!(tuple_mask.len(), 3, "kachel-rt: the rank tuple is three words");
    let positions_ty = items[2].clone();
    let line_ty = inside(&positions_ty).clone();
    let int_ty = inside(&line_ty).clone();
    let int_mask = type_info(&int_ty).layout().ptrs().to_vec();

    let query = str_get(*args);
    let entries: Vec<Vec<&str>> = array_words(*args.add(1))
        .iter()
        .map(|&texts| array_words(texts).iter().map(|&text| str_get(text)).collect())
        .collect();
    debug_assert_eq!(entries.len(), array_len(*args.add(1)));

    let hits = rank(query, &entries);
    let mut words = Vec::with_capacity(hits.len() * 3);
    for hit in &hits {
        let lines: Vec<u64> = hit
            .positions
            .iter()
            .map(|line| {
                let scalars: Vec<u64> = line.iter().map(|&i| i as u64).collect();
                array_new(int_ty.clone(), int_mask.clone(), scalars.len(), scalars)
            })
            .collect();
        words.push(hit.index as u64);
        words.push(hit.score as u64);
        words.push(array_new(line_ty.clone(), vec![true], lines.len(), lines));
    }
    let array = array_new(tuple_ty, tuple_mask, hits.len(), words);
    put_words(ret, &[array]);
    OK
}
