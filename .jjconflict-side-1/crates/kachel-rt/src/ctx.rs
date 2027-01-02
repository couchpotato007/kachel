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
    /// The callback that calls a closure, installed by the backend (see `CallHook`).
    pub call: Option<CallHook>,
}

/// A panic raised by a native: its stable code, its message, and the file and byte span it is reported at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtPanic {
    pub code: &'static str,
    pub message: String,
    pub file: String,
    pub span: (usize, usize),
}

impl RtCtx {
    /// Records a panic of a native and returns `PANIC`. The backend attaches the location.
    pub fn raise(&mut self, code: &'static str, message: impl Into<String>) -> u32 {
        self.panicking = 1;
        self.panic = Some(RtPanic { code, message: message.into(), file: String::new(), span: (0, 0) });
        PANIC
    }
}

/// The callback a backend installs to call a closure from a native (ADR 0036, "Natives (M3-05)"). `closure` is the
/// closure object, borrowed. `tys` are the types of the closure's parameters followed by its result type (a lambda
/// carries no types at run time, so the native passes them). `args` are the argument words, borrowed; `ret` is room
/// for the result's words, which the native then owns. Returns `OK` or `PANIC`.
///
/// # Safety
/// The caller passes a valid context with `call` set by the backend, and `tys` with one entry per parameter and the
/// result, `args` with the parameters' words, and `ret` with room for the result's words.
pub type CallHook = unsafe extern "C" fn(
    ctx: *mut RtCtx,
    closure: u64,
    tys: *const &'static TypeInfo,
    args: *const u64,
    ret: *mut u64,
) -> u32;

/// Calls the closure `closure` from a native. `sig` are the parameter types then the result type; `args` the
/// parameters' words; `ret` room for the result's words. Returns `OK` or `PANIC`.
///
/// # Safety
/// `ctx` is the context of the running native, with `call` set; `closure` is a live closure object; `args` and `ret`
/// have the words that `sig` gives.
pub unsafe fn call_closure(
    ctx: *mut RtCtx,
    closure: u64,
    sig: &[&'static TypeInfo],
    args: &[u64],
    ret: &mut [u64],
) -> u32 {
    let hook = (*ctx).call.expect("kachel-rt: the backend installs the callback before it runs a native");
    hook(ctx, closure, sig.as_ptr(), args.as_ptr(), ret.as_mut_ptr())
}

/// A native function. `tys` are the concrete type arguments of the call, in the order of the signature's type
/// variables (the first occurrence in the parameters, then the result). `args` are the argument words in order
/// (unboxed tuples and records flattened), borrowed. `ret` is room for the result's words, which the caller owns.
/// Returns `OK` or `PANIC`.
///
/// # Safety
/// The caller passes a valid context, `tys` with one entry per type variable of the native, an args array with the
/// words of the parameters, and a ret array with room for the words of the result.
pub type NativeFn =
    unsafe extern "C" fn(ctx: *mut RtCtx, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32;
