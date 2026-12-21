//! The `kachel/style` native on the runtime layout (ADR 0033, M4 ticket #91). `step_raw` checks the step of the spacing
//! scale. It is a plain native, not a service, so it runs in a program without a session on both backends.

use kachel_std::StyleOp;

use crate::natives::put_words;
use crate::typeinfo::TypeInfo;
use crate::{NativeFn, RtCtx, OK};

/// The native of a `kachel/style` operation.
pub fn style_fn(op: StyleOp) -> NativeFn {
    match op {
        StyleOp::StepRaw => step_raw,
        StyleOp::PercentRaw => percent_raw,
    }
}

/// `step_raw(n: int): int`: `n` for `n >= 0`; panics (E0514) otherwise.
unsafe extern "C" fn step_raw(ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    let n = *args as i64;
    if n < 0 {
        return (*ctx).raise("E0514", format!("the step of the spacing scale must be >= 0, found {n}"));
    }
    put_words(ret, &[n as u64]);
    OK
}

/// `percent_raw(n: int): int`: `n` for `0 <= n <= 100`; panics (E0515) otherwise.
unsafe extern "C" fn percent_raw(
    ctx: *mut RtCtx,
    _tys: *const &'static TypeInfo,
    args: *const u64,
    ret: *mut u64,
) -> u32 {
    let n = *args as i64;
    if !(0..=100).contains(&n) {
        return (*ctx).raise("E0515", format!("opacity must be between 0 and 100, found {n}"));
    }
    put_words(ret, &[n as u64]);
    OK
}
