//! The natives of the standard library and of the built-ins, on the runtime layout (ADR 0036, "Natives (M3-05)"). Each is
//! an `extern "C"` function of the `NativeFn` convention. `builtin_fn` gives the one for a built-in, or `None` while the
//! built-in still runs on the interpreter's values.

mod builtins;

#[cfg(test)]
mod tests;

pub use builtins::builtin_fn;
