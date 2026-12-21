//! The float and math natives on the runtime layout (ADR 0036, "Natives (M3-05)"): the float functions of `std/math` and
//! its predicates and wrapping integer operations. None takes a type argument, and none panics.

use kachel_std::{FloatOp, MathOp};

use crate::typeinfo::TypeInfo;
use crate::{NativeFn, RtCtx, OK};

/// Defines a native of one float argument: `$f` maps it to a float.
macro_rules! unary {
    ($name:ident, $f:expr) => {
        unsafe extern "C" fn $name(
            _ctx: *mut RtCtx,
            _tys: *const &'static TypeInfo,
            args: *const u64,
            ret: *mut u64,
        ) -> u32 {
            let f: fn(f64) -> f64 = $f;
            *ret = f(f64::from_bits(*args)).to_bits();
            OK
        }
    };
}

/// Defines a native of two float arguments (`args[0]` first): `$f` maps them to a float.
macro_rules! binary {
    ($name:ident, $f:expr) => {
        unsafe extern "C" fn $name(
            _ctx: *mut RtCtx,
            _tys: *const &'static TypeInfo,
            args: *const u64,
            ret: *mut u64,
        ) -> u32 {
            let f: fn(f64, f64) -> f64 = $f;
            *ret = f(f64::from_bits(*args), f64::from_bits(*args.add(1))).to_bits();
            OK
        }
    };
}

/// Defines a native of one float argument that gives a bool.
macro_rules! predicate {
    ($name:ident, $f:expr) => {
        unsafe extern "C" fn $name(
            _ctx: *mut RtCtx,
            _tys: *const &'static TypeInfo,
            args: *const u64,
            ret: *mut u64,
        ) -> u32 {
            let f: fn(f64) -> bool = $f;
            *ret = u64::from(f(f64::from_bits(*args)));
            OK
        }
    };
}

/// Defines a native of two int arguments that gives an int (two's complement, never panics).
macro_rules! wrapping {
    ($name:ident, $f:expr) => {
        unsafe extern "C" fn $name(
            _ctx: *mut RtCtx,
            _tys: *const &'static TypeInfo,
            args: *const u64,
            ret: *mut u64,
        ) -> u32 {
            let f: fn(i64, i64) -> i64 = $f;
            *ret = f(*args as i64, *args.add(1) as i64) as u64;
            OK
        }
    };
}

unary!(sqrt, |x| x.sqrt());
binary!(pow, |x, y| x.powf(y));
unary!(floor, |x| x.floor());
unary!(ceil, |x| x.ceil());
unary!(round, |x| x.round());
unary!(trunc, |x| x.trunc());
unary!(abs, |x| x.abs());
unary!(sin, |x| x.sin());
unary!(cos, |x| x.cos());
unary!(tan, |x| x.tan());
unary!(exp, |x| x.exp());
unary!(ln, |x| x.ln());
unary!(log10, |x| x.log10());
binary!(atan2, |y, x| y.atan2(x));
predicate!(is_nan, |x| x.is_nan());
predicate!(is_finite, |x| x.is_finite());
wrapping!(wrapping_add, |a, b| a.wrapping_add(b));
wrapping!(wrapping_sub, |a, b| a.wrapping_sub(b));
wrapping!(wrapping_mul, |a, b| a.wrapping_mul(b));

/// The native of a float operation.
pub fn float_fn(op: FloatOp) -> NativeFn {
    match op {
        FloatOp::Sqrt => sqrt,
        FloatOp::Pow => pow,
        FloatOp::Floor => floor,
        FloatOp::Ceil => ceil,
        FloatOp::Round => round,
        FloatOp::Trunc => trunc,
        FloatOp::Abs => abs,
        FloatOp::Sin => sin,
        FloatOp::Cos => cos,
        FloatOp::Tan => tan,
        FloatOp::Exp => exp,
        FloatOp::Ln => ln,
        FloatOp::Log10 => log10,
        FloatOp::Atan2 => atan2,
    }
}

/// The native of a math operation that is not float to float.
pub fn math_fn(op: MathOp) -> NativeFn {
    match op {
        MathOp::IsNan => is_nan,
        MathOp::IsFinite => is_finite,
        MathOp::WrappingAdd => wrapping_add,
        MathOp::WrappingSub => wrapping_sub,
        MathOp::WrappingMul => wrapping_mul,
    }
}
