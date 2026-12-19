//! The calling convention of natives (ADR 0036): `extern "C" fn(ctx, tys, args, ret) -> u32`, shared by both backends.

use crate::typeinfo::TypeInfo;

/// The return code of a native that succeeded; its result is in `ret`.
pub const OK: u32 = 0;
/// The return code of a native that panicked; the panic is in `RtCtx::panic`.
pub const PANIC: u32 = 1;

/// The context of one run, passed to every native. It starts with the panic flag, as the JIT context does (ADR 0039).
#[repr(C)]
#[derive(Debug, Default)]
pub struct RtCtx {
    /// 1 while a panic is pending, 0 otherwise.
    pub panicking: u8,
    /// The pending panic, set with `panicking`.
    pub panic: Option<RtPanic>,
}

/// A panic raised by a native: its stable code, its message, and the file and byte span it is reported at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtPanic {
    pub code: &'static str,
    pub message: String,
    pub file: String,
    pub span: (usize, usize),
}

/// A native function. `tys` are the concrete type arguments of the call, in the order of the signature's type
/// variables (null when there are none). `args` are the argument words in order (unboxed tuples and records
/// flattened), borrowed. `ret` is room for the result's words, which the caller owns. Returns `OK` or `PANIC`.
///
/// # Safety
/// The caller passes a valid context, `tys` with one entry per type variable of the native, an args array with the
/// words of the parameters, and a ret array with room for the words of the result.
pub type NativeFn = unsafe extern "C" fn(ctx: *mut RtCtx, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32;
