//! The `std/time` natives on the runtime layout (ADR 0036, "Services (M3-06)"). `format` formats in the zone of the runtime
//! (`time::install_zone`). `now` and `after` are a source and an action of the event loop: they stay in `kachel-ir`.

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
        TimeOp::Now | TimeOp::After => None,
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
