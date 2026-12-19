//! The standard library (SPEC section 9, ADR 0007): packages written in Kachel and embedded in the
//! binary, plus intrinsics, which are functions implemented in Rust. An intrinsic is a `pub` item of
//! its package; its type is written as a signature (`signature`: a function type and an optional `where`
//! clause, parsed like an annotation). `kachel-sema` declares the items, `kachel-ir` runs the native functions.

/// The native implementation of an intrinsic. `Float` takes and returns floats and needs no runtime
/// representation. `Map` is an operation on `Map[k, v]` values, which the interpreter owns, so the
/// operation is named here and run there.
#[derive(Debug, Clone, Copy)]
pub enum Native {
    Float(fn(&[f64]) -> f64),
    Map(MapOp),
}

/// The operations of `Map[k, v]` (M1 ticket #11). Keys need `hash`, which the signature states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapOp {
    /// `new(): Map[k, v]`
    New,
    /// `from(pairs: [(k, v)]): Map[k, v]`, later pairs replace earlier ones with the same key.
    From,
    /// `has(m, k): bool`
    Has,
    /// `fetch(m, k): v`: the value of a key that is present. `get` (in Kachel) checks with `has` first.
    Fetch,
    /// `insert(m, k, v): Map[k, v]`
    Insert,
    /// `remove(m, k): Map[k, v]`
    Remove,
    /// `len(m): int`
    Len,
    /// `keys(m): [k]`, in insertion order.
    Keys,
    /// `values(m): [v]`, in insertion order.
    Values,
}

/// One intrinsic: `package` is the import path of its package, `signature` a function type with an
/// optional `where` clause (for example `fn(Map[k, v], k) -> bool where hash k`).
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
    StdPackage {
        path: "std/map",
        files: &[("map.kl", include_str!("../std/map/map.kl"))],
    },
    StdPackage {
        path: "std/array",
        files: &[("array.kl", include_str!("../std/array/array.kl"))],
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
    Intrinsic {
        package: "std/map",
        name: "new",
        signature: "fn() -> Map[k, v] where hash k",
        native: Native::Map(MapOp::New),
    },
    Intrinsic {
        package: "std/map",
        name: "from",
        signature: "fn([(k, v)]) -> Map[k, v] where hash k",
        native: Native::Map(MapOp::From),
    },
    Intrinsic {
        package: "std/map",
        name: "has",
        signature: "fn(Map[k, v], k) -> bool where hash k",
        native: Native::Map(MapOp::Has),
    },
    Intrinsic {
        package: "std/map",
        name: "fetch",
        signature: "fn(Map[k, v], k) -> v where hash k",
        native: Native::Map(MapOp::Fetch),
    },
    Intrinsic {
        package: "std/map",
        name: "insert",
        signature: "fn(Map[k, v], k, v) -> Map[k, v] where hash k",
        native: Native::Map(MapOp::Insert),
    },
    Intrinsic {
        package: "std/map",
        name: "remove",
        signature: "fn(Map[k, v], k) -> Map[k, v] where hash k",
        native: Native::Map(MapOp::Remove),
    },
    Intrinsic {
        package: "std/map",
        name: "len",
        signature: "fn(Map[k, v]) -> int where hash k",
        native: Native::Map(MapOp::Len),
    },
    Intrinsic {
        package: "std/map",
        name: "keys",
        signature: "fn(Map[k, v]) -> [k] where hash k",
        native: Native::Map(MapOp::Keys),
    },
    Intrinsic {
        package: "std/map",
        name: "values",
        signature: "fn(Map[k, v]) -> [v] where hash k",
        native: Native::Map(MapOp::Values),
    },
];

/// The intrinsics of one package.
pub fn intrinsics_of(package: &str) -> impl Iterator<Item = &'static Intrinsic> + '_ {
    INTRINSICS.iter().filter(move |i| i.package == package)
}
