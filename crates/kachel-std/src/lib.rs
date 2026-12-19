//! The standard library (SPEC section 9, ADR 0007): packages written in Kachel and embedded in the
//! binary, plus intrinsics, which are functions implemented in Rust. An intrinsic is a `pub` item of
//! its package; its type is written as an annotation (`signature`) and parsed like any other.
//! `kachel-sema` declares the items, `kachel-ir` runs the native functions.

/// A Rust function behind an intrinsic. The shapes grow with the standard library tickets; for now
/// the only shape is a float function of one argument.
#[derive(Debug, Clone, Copy)]
pub enum Native {
    FloatFn(fn(f64) -> f64),
}

/// One intrinsic: `package` is the import path of its package, `signature` a type annotation.
pub struct Intrinsic {
    pub package: &'static str,
    pub name: &'static str,
    pub signature: &'static str,
    pub native: Native,
}

/// One standard package: its import path and its source files (file name, text).
pub struct StdPackage {
    pub path: &'static str,
    pub files: &'static [(&'static str, &'static str)],
}

/// The standard packages.
pub const PACKAGES: &[StdPackage] = &[StdPackage {
    path: "std/math",
    files: &[("math.kl", include_str!("../std/math/math.kl"))],
}];

/// The intrinsics of all standard packages.
pub const INTRINSICS: &[Intrinsic] = &[Intrinsic {
    package: "std/math",
    name: "sqrt",
    signature: "fn(float) -> float",
    native: Native::FloatFn(f64::sqrt),
}];

/// The intrinsics of one package.
pub fn intrinsics_of(package: &str) -> impl Iterator<Item = &'static Intrinsic> + '_ {
    INTRINSICS.iter().filter(move |i| i.package == package)
}
