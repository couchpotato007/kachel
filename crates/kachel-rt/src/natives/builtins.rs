//! The built-in functions that run on the runtime layout (ADR 0036, "Natives (M3-05)"). A built-in whose signature has type
//! variables takes them in `tys`, in the order of the signature.

use kachel_sema::Builtin;

use crate::heap::array_len;
use crate::typeinfo::TypeInfo;
use crate::{NativeFn, RtCtx, OK};

/// The native of a built-in, or `None` while the built-in runs on the interpreter's values.
pub fn builtin_fn(builtin: Builtin) -> Option<NativeFn> {
    match builtin {
        Builtin::Len => Some(len),
        _ => None,
    }
}

/// `forall a. fn([a]) -> int`: the number of elements of the array in `args[0]`.
unsafe extern "C" fn len(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    *ret = array_len(*args) as u64;
    OK
}
