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

/// The hash of one corner of a cell of `noise` (ADR 0084, #190): integer mixing with wrapping `u32` arithmetic, then the
/// top 24 bits as a value in 0 to 1. The WGSL of the shader functions (#191) repeats these steps in `u32`; both must match.
fn corner_hash(x: u32, y: u32) -> f64 {
    let mut h = x.wrapping_mul(1_597_334_673) ^ y.wrapping_mul(3_812_015_801);
    h = (h ^ (h >> 16)).wrapping_mul(73_244_475);
    h = (h ^ (h >> 16)).wrapping_mul(73_244_475);
    h ^= h >> 16;
    f64::from(h >> 8) / 16_777_215.0
}

/// The value noise of the place (`x`, `y`) (ADR 0084): the hashes of the four corners of its cell, mixed with the
/// smoothstep weights `u = f * f * (3 - 2 f)` of the place inside the cell. A place that is not finite gives 0.
/// The WGSL of #191 repeats the same steps (`corner_hash` and `u`), in f32 and u32; both must match.
pub fn value_noise(x: f64, y: f64) -> f64 {
    if !x.is_finite() || !y.is_finite() {
        return 0.0;
    }
    let (cx, cy) = (x.floor(), y.floor());
    let (fx, fy) = (x - cx, y - cy);
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let (ix, iy) = (cx as i64, cy as i64);
    // Wrapping keeps the corners of huge places in `u32`; `as u32` takes the low 32 bits of the two's complement.
    let (x0, x1) = (ix as u32, ix.wrapping_add(1) as u32);
    let (y0, y1) = (iy as u32, iy.wrapping_add(1) as u32);
    let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
    let low = lerp(corner_hash(x0, y0), corner_hash(x1, y0), ux);
    let high = lerp(corner_hash(x0, y1), corner_hash(x1, y1), ux);
    lerp(low, high, uy)
}

unsafe extern "C" fn noise(_ctx: *mut RtCtx, _tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    // A `Vec2` argument is two words: its `x` and then its `y`.
    *ret = value_noise(f64::from_bits(*args), f64::from_bits(*args.add(1))).to_bits();
    OK
}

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
        MathOp::Noise => noise,
    }
}
