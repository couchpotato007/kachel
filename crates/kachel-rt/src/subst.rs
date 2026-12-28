//! Concrete types of polymorphic code (ADR 0036, "Interpreter (M3-08)"). A call frame carries a substitution from the type
//! and row variables of its function to concrete types. The concrete type of an expression is the substitution applied to
//! the expression's type. A lambda value and the instances of a function are named by an instance id: an index into the
//! thread-local table of interned `(function, substitution)` pairs.

use kachel_sema::Ty;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Type and row variables to the concrete types they stand for. Keys are the checker's variable ids.
pub type Subst = BTreeMap<u32, Ty>;

/// The substitution `s` applied to `ty`. A variable that `s` does not bind stays a variable. A row variable that `s` binds
/// to a record adds its fields to the record.
pub fn apply(ty: &Ty, s: &Subst) -> Ty {
    if s.is_empty() {
        return ty.clone();
    }
    match ty {
        Ty::Var(v) => s.get(v).cloned().unwrap_or(Ty::Var(*v)),
        Ty::Fn(params, ret) => Ty::Fn(params.iter().map(|p| apply(p, s)).collect(), Box::new(apply(ret, s))),
        Ty::Tuple(items) => Ty::Tuple(items.iter().map(|t| apply(t, s)).collect()),
        Ty::Record(fields, tail) => {
            let mut out: Vec<(String, Ty)> = fields.iter().map(|(l, t)| (l.clone(), apply(t, s))).collect();
            match tail.and_then(|v| s.get(&v)) {
                Some(Ty::Record(more, more_tail)) => {
                    out.extend(more.iter().map(|(l, t)| (l.clone(), t.clone())));
                    out.sort_by(|a, b| a.0.cmp(&b.0));
                    Ty::Record(out, *more_tail)
                }
                // A row variable is only ever bound to a record (see `matches`).
                _ => Ty::Record(out, *tail),
            }
        }
        Ty::Enum { id, name, args } => {
            Ty::Enum { id: *id, name: name.clone(), args: args.iter().map(|t| apply(t, s)).collect() }
        }
        Ty::Alias { ty, .. } => apply(ty, s),
        Ty::Array(t) => Ty::Array(Box::new(apply(t, s))),
        Ty::Map(k, v) => Ty::Map(Box::new(apply(k, s)), Box::new(apply(v, s))),
        other => other.clone(),
    }
}

/// The concrete type of `ty` under `s`: the variables that `s` does not bind become `unit` (their values are never read:
/// the type occurs in no argument or result). An open row that stays open is closed as well. One walk over the type:
/// the compiler asks this for every expression (#244).
pub fn close(ty: &Ty, s: &Subst) -> Ty {
    // What a variable is bound to is closed on its own: `s` does not apply inside it.
    let bound = |t: &Ty| close(t, &Subst::new());
    let all = |items: &[Ty]| items.iter().map(|t| close(t, s)).collect();
    match ty {
        Ty::Var(v) => s.get(v).map_or(Ty::Unit, bound),
        Ty::Fn(params, ret) => Ty::Fn(all(params), Box::new(close(ret, s))),
        Ty::Tuple(items) => Ty::Tuple(all(items)),
        Ty::Record(fields, tail) => {
            let mut out: Vec<(String, Ty)> = fields.iter().map(|(l, t)| (l.clone(), close(t, s))).collect();
            // A row variable is only ever bound to a record (see `matches`).
            if let Some(Ty::Record(more, _)) = tail.and_then(|v| s.get(&v)) {
                out.extend(more.iter().map(|(l, t)| (l.clone(), bound(t))));
                out.sort_by(|a, b| a.0.cmp(&b.0));
            }
            Ty::Record(out, None)
        }
        Ty::Enum { id, name, args } => Ty::Enum { id: *id, name: name.clone(), args: all(args) },
        Ty::Alias { ty, .. } => close(ty, s),
        Ty::Array(t) => Ty::Array(Box::new(close(t, s))),
        Ty::Map(k, v) => Ty::Map(Box::new(close(k, s)), Box::new(close(v, s))),
        other => other.clone(),
    }
}

/// Whether `ty` has a type variable, or an open row: the types that `close` changes.
pub fn has_var(ty: &Ty) -> bool {
    match ty {
        Ty::Var(_) => true,
        Ty::Record(fields, tail) => tail.is_some() || fields.iter().any(|(_, t)| has_var(t)),
        Ty::Fn(params, ret) => params.iter().any(has_var) || has_var(ret),
        Ty::Tuple(items) => items.iter().any(has_var),
        Ty::Enum { args, .. } => args.iter().any(has_var),
        Ty::Alias { ty, .. } => has_var(ty),
        Ty::Array(t) => has_var(t),
        Ty::Map(k, v) => has_var(k) || has_var(v),
        _ => false,
    }
}

/// Matches the generic `pattern` against the concrete `concrete` and extends `s` with the variables of `pattern` (one-way:
/// `concrete` is not inferred). Row variables take the fields that the pattern does not name. False when the two do not
/// match, or when a variable is already bound to a different type.
pub fn matches(pattern: &Ty, concrete: &Ty, s: &mut Subst) -> bool {
    let concrete = strip(concrete);
    match strip(pattern) {
        Ty::Var(v) => match s.get(v) {
            Some(bound) => bound == concrete,
            None => {
                s.insert(*v, concrete.clone());
                true
            }
        },
        Ty::Fn(params, ret) => match concrete {
            Ty::Fn(cparams, cret) => {
                params.len() == cparams.len()
                    && params.iter().zip(cparams).all(|(p, c)| matches(p, c, s))
                    && matches(ret, cret, s)
            }
            _ => false,
        },
        Ty::Tuple(items) => match concrete {
            Ty::Tuple(citems) => items.len() == citems.len() && items.iter().zip(citems).all(|(p, c)| matches(p, c, s)),
            _ => false,
        },
        Ty::Record(fields, tail) => match concrete {
            Ty::Record(cfields, ctail) => match_row(fields, *tail, cfields, *ctail, s),
            _ => false,
        },
        Ty::Enum { id, args, .. } => match concrete {
            Ty::Enum { id: cid, args: cargs, .. } => {
                id == cid && args.len() == cargs.len() && args.iter().zip(cargs).all(|(p, c)| matches(p, c, s))
            }
            _ => false,
        },
        Ty::Array(t) => match concrete {
            Ty::Array(c) => matches(t, c, s),
            _ => false,
        },
        Ty::Map(k, v) => match concrete {
            Ty::Map(ck, cv) => matches(k, ck, s) && matches(v, cv, s),
            _ => false,
        },
        other => other == concrete,
    }
}

/// The record row of `pattern` against `concrete`: each pattern field is matched by label; the fields the pattern does not
/// name go to its row variable, which is bound to the rest of the row (or the row must have no rest when it is closed).
fn match_row(
    fields: &[(String, Ty)],
    tail: Option<u32>,
    cfields: &[(String, Ty)],
    ctail: Option<u32>,
    s: &mut Subst,
) -> bool {
    let mut rest = Vec::new();
    for (label, cty) in cfields {
        match fields.iter().find(|(l, _)| l == label) {
            Some((_, pty)) => {
                if !matches(pty, cty, s) {
                    return false;
                }
            }
            None => rest.push((label.clone(), cty.clone())),
        }
    }
    if fields.iter().any(|(l, _)| !cfields.iter().any(|(c, _)| c == l)) {
        return false;
    }
    match tail {
        Some(v) => {
            let row = Ty::Record(rest, ctail);
            match s.get(&v) {
                Some(bound) => bound == &row,
                None => {
                    s.insert(v, row);
                    true
                }
            }
        }
        None => rest.is_empty() && ctail.is_none(),
    }
}

/// The type behind any aliases.
fn strip(ty: &Ty) -> &Ty {
    match ty {
        Ty::Alias { ty, .. } => strip(ty),
        other => other,
    }
}

thread_local! {
    static INSTANCES: RefCell<Instances> = RefCell::new(Instances::default());
}

#[derive(Default)]
struct Instances {
    list: Vec<(usize, Subst)>,
    ids: HashMap<(usize, Subst), u32>,
    /// The ids that an element names (see `element_instance`).
    elements: BTreeSet<u32>,
}

/// The instance id of function `func` under `s`: the same pair always gets the same id (ADR 0036, M3-08).
pub fn instance(func: usize, s: &Subst) -> u32 {
    INSTANCES.with(|t| {
        let mut t = t.borrow_mut();
        if let Some(id) = t.ids.get(&(func, s.clone())) {
            return *id;
        }
        let id = t.list.len() as u32;
        t.list.push((func, s.clone()));
        t.ids.insert((func, s.clone()), id);
        id
    })
}

/// The instance id of `func` under `s` (see `instance`), which an element of the program names: the id is marked, so that
/// `element_instances` lists it. A component called directly is interned by `instance` only.
pub fn element_instance(func: usize, s: &Subst) -> u32 {
    let id = instance(func, s);
    INSTANCES.with(|t| t.borrow_mut().elements.insert(id));
    id
}

/// The ids made by `element_instance` on this thread, in ascending order.
pub fn element_instances() -> Vec<u32> {
    INSTANCES.with(|t| t.borrow().elements.iter().copied().collect())
}

/// The function and substitution of an instance id made by `instance`.
pub fn instance_of(id: u32) -> (usize, Subst) {
    INSTANCES.with(|t| t.borrow().list[id as usize].clone())
}
