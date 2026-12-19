//! The natives of the standard library and of the built-ins, on the runtime layout (ADR 0036, "Natives (M3-05)"). Each is
//! an `extern "C"` function of the `NativeFn` convention. `native_fn` and `builtin_fn` give the one for an operation, or
//! `None` while the operation still runs on the interpreter's values.

mod builtins;
mod math;

#[cfg(test)]
mod tests;

use kachel_std::Native;

pub use builtins::builtin_fn;

use crate::NativeFn;

/// The native of an intrinsic of the standard library, or `None` while it runs on the interpreter's values.
pub fn native_fn(native: Native) -> Option<NativeFn> {
    match native {
        Native::Float(op) => Some(math::float_fn(op)),
        Native::Math(op) => Some(math::math_fn(op)),
        _ => None,
    }
}
