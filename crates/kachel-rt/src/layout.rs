//! The layout of a type: how many words its values take and which of them are heap pointers (ADR 0036, "Layout
//! details (M3-04)").

use kachel_sema::Ty;

/// Tuples and records with at most this many words (of their items' layouts) are passed unboxed; larger ones are one
/// heap pointer to a boxed object (32 bytes).
pub const UNBOXED_WORDS: usize = 4;

/// What the layout needs to know about the program's enums: whether an enum has a variant with payload. An enum with
/// such a variant is one heap pointer in every value, fieldless variants included; an enum without one is one tag word.
pub trait Decls {
    fn has_payload(&self, enum_id: usize) -> bool;
}

/// The words of a value of a concrete type, each marked as a heap pointer or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    ptrs: Vec<bool>,
}

impl Layout {
    /// The layout of the concrete type `ty`.
    ///
    /// Panics on a type variable or an open record row: those have no layout, and reaching one is a bug.
    pub fn of(ty: &Ty, decls: &dyn Decls) -> Layout {
        Layout { ptrs: ptrs_of(ty, decls) }
    }

    /// The number of words.
    pub fn words(&self) -> usize {
        self.ptrs.len()
    }

    /// For each word, whether it is a heap pointer.
    pub fn ptrs(&self) -> &[bool] {
        &self.ptrs
    }

    /// Whether a tuple or record type is passed as one boxed pointer (its items take more than `UNBOXED_WORDS`).
    /// Other types are never boxed in this sense.
    pub fn is_boxed_aggregate(ty: &Ty, decls: &dyn Decls) -> bool {
        match ty {
            Ty::Alias { ty, .. } => Layout::is_boxed_aggregate(ty, decls),
            Ty::Tuple(items) => flat_words(items.iter(), decls) > UNBOXED_WORDS,
            Ty::Record(fields, None) => flat_words(fields.iter().map(|(_, t)| t), decls) > UNBOXED_WORDS,
            _ => false,
        }
    }
}

fn ptrs_of(ty: &Ty, decls: &dyn Decls) -> Vec<bool> {
    match ty {
        Ty::Alias { ty, .. } => ptrs_of(ty, decls),
        Ty::Int | Ty::Float | Ty::Length | Ty::Duration | Ty::Time | Ty::Bool | Ty::Color | Ty::Signal => vec![false],
        Ty::Unit => Vec::new(),
        Ty::Range => vec![false, false],
        // A vector is one plain word per component (ADR 0084): f64 values, never a pointer.
        Ty::Vec(n) => vec![false; usize::from(*n)],
        Ty::Str | Ty::Array(_) | Ty::Map(..) | Ty::Regex | Ty::Bytes | Ty::Fn(..) => vec![true],
        Ty::Enum { id, .. } => vec![decls.has_payload(*id)],
        Ty::Tuple(items) => aggregate(items.iter(), decls),
        Ty::Record(fields, None) => aggregate(fields.iter().map(|(_, t)| t), decls),
        Ty::Record(_, Some(_)) => {
            panic!("kachel-rt: a record with an open row has no layout (a type variable is a bug)")
        }
        Ty::Error => {
            panic!("kachel-rt: the type of an error node has no layout (a program with a syntax error does not run)")
        }
        Ty::Var(_) => panic!("kachel-rt: a type variable has no layout (a type variable is a bug)"),
        // An element or a control-flow region is an opaque object (ADR 0036, "Signals and UI").
        Ty::Element => vec![true],
    }
}

/// The words of an aggregate: its items' words in order when they fit unboxed, else one boxed pointer.
fn aggregate<'a>(items: impl Iterator<Item = &'a Ty>, decls: &dyn Decls) -> Vec<bool> {
    let flat: Vec<bool> = items.flat_map(|t| ptrs_of(t, decls)).collect();
    if flat.len() <= UNBOXED_WORDS {
        flat
    } else {
        vec![true]
    }
}

fn flat_words<'a>(items: impl Iterator<Item = &'a Ty>, decls: &dyn Decls) -> usize {
    items.map(|t| ptrs_of(t, decls).len()).sum()
}
