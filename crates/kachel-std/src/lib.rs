//! The standard library (SPEC section 9, ADR 0007): packages written in Kachel and embedded in the
//! binary, plus intrinsics, which are functions implemented in Rust. An intrinsic is a `pub` item of
//! its package; its type is written as an annotation (`signature`) and parsed like any other.
//! `kachel-sema` declares the items, `kachel-ir` runs the native functions.

/// A Rust function behind an intrinsic. The shapes grow with the standard library tickets. For now the
/// only shape takes any number of `float` arguments and returns a `float`; the signature of the intrinsic
/// must say so, and the lowering checks it.
#[derive(Debug, Clone, Copy)]
pub enum Native {
    Float(fn(&[f64]) -> f64),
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

/// The import path of the prelude. It is not importable: its names are in every package already.
pub const PRELUDE_PATH: &str = "std/prelude";

/// The standard packages. The prelude is loaded with every program (see `kachel-sema`).
pub const PACKAGES: &[StdPackage] = &[
    StdPackage {
        path: PRELUDE_PATH,
        files: &[("prelude.kl", include_str!("../std/prelude/prelude.kl"))],
    },
    StdPackage {
        path: "std/math",
        files: &[("math.kl", include_str!("../std/math/math.kl"))],
    },
];

fn sqrt(args: &[f64]) -> f64 {
    args[0].sqrt()
}

fn pow(args: &[f64]) -> f64 {
    args[0].powf(args[1])
}

/// The intrinsics of all standard packages.
pub const INTRINSICS: &[Intrinsic] = &[
    Intrinsic {
        package: "std/math",
        name: "sqrt",
        signature: "fn(float) -> float",
        native: Native::Float(sqrt),
    },
    Intrinsic {
        package: "std/math",
        name: "pow",
        signature: "fn(float, float) -> float",
        native: Native::Float(pow),
    },
];

/// The intrinsics of one package.
pub fn intrinsics_of(package: &str) -> impl Iterator<Item = &'static Intrinsic> + '_ {
    INTRINSICS.iter().filter(move |i| i.package == package)
}
