//! Types as the checker sees them. `Var` is a unification variable; `Checker` owns the substitution.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Ty {
    /// The type of an error node (ADR 0087). It equals every type and satisfies every constraint, so nothing that
    /// follows from a syntax error is reported. A program with one does not run.
    Error,
    Int,
    Float,
    /// `Length`: pixels, an `f64` (M2).
    Length,
    /// `Duration`: milliseconds, an `i64` (M2).
    Duration,
    /// `Color`: RGBA bytes (M2).
    Color,
    /// `Vec2`, `Vec3` or `Vec4` (ADR 0084): the number of `float` components, 2, 3 or 4.
    Vec(u8),
    /// `Regex`: a compiled regular expression (M2 ticket #23, ADR 0021). No constraint holds for it.
    Regex,
    /// `Bytes`: an opaque payload of any bytes (#262, part A). No constraint holds for it, as for a regex.
    Bytes,
    /// `Time`: UTC milliseconds since the epoch, an `i64` (M2 ticket #24).
    Time,
    /// `Element`: the value of an element expression (SPEC 10.1). It is opaque: no constraint holds for it.
    Element,
    Bool,
    Str,
    Unit,
    Fn(Vec<Ty>, Box<Ty>),
    Tuple(Vec<Ty>),
    /// A record, or a row (the fields of a record type, with the rest of the row). The fields are sorted
    /// by label and each label appears once. The tail is a row variable, or `None` for a closed row (SPEC 6.3).
    Record(Vec<(String, Ty)>, Option<u32>),
    /// A nominal enum type: the global id of its declaration, its name (for messages) and its type
    /// arguments (SPEC 6.4). Two enum types are equal when the ids and the arguments are.
    Enum {
        id: usize,
        name: String,
        args: Vec<Ty>,
    },
    /// A type written with an alias (SPEC 6.2): the alias name, its arguments and the type it stands for.
    /// Transparent to unification (`shallow` removes it); diagnostics print the name.
    Alias {
        name: String,
        args: Vec<Ty>,
        ty: Box<Ty>,
    },
    /// `[a]`: an array of one element type (M1 ticket #11).
    Array(Box<Ty>),
    /// `Map[k, v]`: a map from keys to values (M1 ticket #11). Keys need `hash`.
    Map(Box<Ty>, Box<Ty>),
    /// `Range`: the integers from a start up to an exclusive end (M1 ticket #11).
    Range,
    /// A signal handle (M3-07, ADR 0036 "Signals and UI"): one word, the id of a signal cell or memo of the runtime. Only
    /// the runtime makes it, as a layout and a conversion; the checker never produces it, and no program type names it.
    Signal,
    Var(u32),
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Ty::Int => write!(f, "int"),
            Ty::Float => write!(f, "float"),
            Ty::Length => write!(f, "Length"),
            Ty::Duration => write!(f, "Duration"),
            Ty::Color => write!(f, "Color"),
            Ty::Vec(n) => write!(f, "Vec{n}"),
            Ty::Regex => write!(f, "Regex"),
            Ty::Bytes => write!(f, "Bytes"),
            Ty::Time => write!(f, "Time"),
            Ty::Element => write!(f, "Element"),
            Ty::Str => write!(f, "string"),
            Ty::Bool => write!(f, "bool"),
            Ty::Unit => write!(f, "()"),
            Ty::Fn(params, ret) => {
                write!(f, "fn(")?;
                for (i, p) in params.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{p}")?;
                }
                write!(f, ") -> {ret}")
            }
            Ty::Tuple(items) => {
                write!(f, "(")?;
                for (i, t) in items.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{t}")?;
                }
                write!(f, ")")
            }
            Ty::Record(fields, tail) => {
                write!(f, "{{")?;
                for (i, (label, t)) in fields.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{label}: {t}")?;
                }
                match tail {
                    Some(v) => write!(f, " | r{v}}}"),
                    None => write!(f, "}}"),
                }
            }
            Ty::Enum { name, args, .. } => {
                write!(f, "{name}")?;
                if !args.is_empty() {
                    write!(f, "[")?;
                    for (i, t) in args.iter().enumerate() {
                        if i > 0 {
                            write!(f, ", ")?;
                        }
                        write!(f, "{t}")?;
                    }
                    write!(f, "]")?;
                }
                Ok(())
            }
            Ty::Alias { name, args, .. } => {
                write!(f, "{name}")?;
                if !args.is_empty() {
                    write!(f, "[")?;
                    for (i, t) in args.iter().enumerate() {
                        if i > 0 {
                            write!(f, ", ")?;
                        }
                        write!(f, "{t}")?;
                    }
                    write!(f, "]")?;
                }
                Ok(())
            }
            Ty::Array(item) => write!(f, "[{item}]"),
            Ty::Map(k, v) => write!(f, "Map[{k}, {v}]"),
            Ty::Range => write!(f, "Range"),
            Ty::Signal => write!(f, "signal"),
            Ty::Error => write!(f, "?"),
            Ty::Var(_) => write!(f, "_"),
        }
    }
}
