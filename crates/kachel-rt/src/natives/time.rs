//! The `std/time` natives on the runtime layout (ADR 0036, "Services (M3-06)"). `format` formats in the zone of the runtime
//! (`time::install_zone`), and `between` and `plus` do the arithmetic of two times (ADR 0107). `now`, `after`
//! and `current` are a source, an action and a clock of the event loop: they stay in `kachel-ir`.

use kachel_std::TimeOp;

use crate::heap::{str_get, str_new};
use crate::natives::put_words;
use crate::time;
use crate::typeinfo::TypeInfo;
use crate::{NativeFn, RtCtx, OK};

/// The native of a `std/time` operation, or `None` for the ones of the event loop.
pub fn time_fn(op: TimeOp) -> Option<NativeFn> {
    match op {
        TimeOp::Format => Some(format_native),
        TimeOp::Between => Some(between_native),
        TimeOp::Plus => Some(plus_native),
        TimeOp::Now | TimeOp::After | TimeOp::Current => None,
    }
}

/// `format(t: Time, fmt: string): string`.
unsafe extern "C" fn format_native(
    _ctx: *mut RtCtx,
    _tys: *const &'static TypeInfo,
    args: *const u64,
    ret: *mut u64,
) -> u32 {
    // SAFETY: the second argument is a live string object, borrowed for the call.
    let text = time::format(*args as i64, str_get(*args.add(1)));
    put_words(ret, &[str_new(&text)]);
    OK
}

/// `between(start: Time, end: Time): Duration`: `end - start` in ms. It panics (E0501) when the result does not fit.
unsafe extern "C" fn between_native(
    ctx: *mut RtCtx,
    _tys: *const &'static TypeInfo,
    args: *const u64,
    ret: *mut u64,
) -> u32 {
    match (*args.add(1) as i64).checked_sub(*args as i64) {
        Some(distance) => {
            put_words(ret, &[distance as u64]);
            OK
        }
        None => (*ctx).raise("E0501", "time.between: the distance does not fit"),
    }
}

/// `plus(t: Time, d: Duration): Time`: `t` moved by `d` ms. It panics (E0501) when the result does not fit.
unsafe extern "C" fn plus_native(
    ctx: *mut RtCtx,
    _tys: *const &'static TypeInfo,
    args: *const u64,
    ret: *mut u64,
) -> u32 {
    match (*args as i64).checked_add(*args.add(1) as i64) {
        Some(time) => {
            put_words(ret, &[time as u64]);
            OK
        }
        None => (*ctx).raise("E0501", "time.plus: the time does not fit"),
    }
}
