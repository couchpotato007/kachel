//! The signatures of the natives and built-ins that run on the runtime layout, and the solving of their type variables
//! against the concrete types of a call (ADR 0036, "Interpreter (M3-08)"). The types come from the call expression, not
//! from the values: an empty container has no element to tell its type.

use std::collections::HashMap;

use kachel_sema::{Builtin, Ty};

use crate::words::{self, HOLE};

/// The parameter types and the result type of a native, with its type variables as `Ty::Var`.
pub(crate) struct Signature<'s> {
    pub params: &'s [Ty],
    pub ret: &'s Ty,
}

/// The signature of a built-in that runs on the runtime layout (`kachel_rt::natives::builtin_fn`).
pub fn builtin_signature(builtin: Builtin) -> Option<(Vec<Ty>, Ty)> {
    let a = || Ty::Var(0);
    let array = || Ty::Array(Box::new(a()));
    Some(match builtin {
        // forall a. fn([a]) -> int
        Builtin::Len => (vec![array()], Ty::Int),
        // forall a. fn(a) -> string
        Builtin::Show => (vec![a()], Ty::Str),
        // fn(float) -> int
        Builtin::Int => (vec![Ty::Float], Ty::Int),
        // forall a where conv a. fn(a) -> float
        Builtin::Float => (vec![a()], Ty::Float),
        // fn(float) -> Length
        Builtin::Px => (vec![Ty::Float], Ty::Length),
        // fn(int) -> Duration
        Builtin::Ms => (vec![Ty::Int], Ty::Duration),
        // forall a. fn([a], a) -> [a]
        Builtin::Append => (vec![array(), a()], array()),
        // fn(int, int) -> Range
        Builtin::Range => (vec![Ty::Int, Ty::Int], Ty::Range),
        // forall a where ord a. fn([a]) -> [a]
        Builtin::Sort => (vec![array()], array()),
        // forall a where ord a. fn(a, a) -> a
        Builtin::Min | Builtin::Max => (vec![a(), a()], a()),
        // `print`, `assert` and `panic` run in the backends.
        Builtin::Print | Builtin::Assert | Builtin::Panic | Builtin::Vec2 | Builtin::Vec3 | Builtin::Vec4 => {
            return None
        }
    })
}

/// Whether the built-in `builtin` runs on the runtime layout: its arguments are passed as words. The others (`print`,
/// `assert`, `panic`) take their arguments as values.
pub fn runs_on_words(builtin: Builtin) -> bool {
    kachel_rt::natives::builtin_fn(builtin).is_some() && builtin_signature(builtin).is_some()
}

/// The type variables of a signature in the order of their first occurrence (parameters, then the result), without
/// holes. The natives take their type arguments in this order.
pub(crate) fn type_vars(params: &[Ty], ret: &Ty) -> Vec<u32> {
    fn walk(ty: &Ty, out: &mut Vec<u32>) {
        match ty {
            Ty::Var(v) if *v != HOLE => {
                if !out.contains(v) {
                    out.push(*v);
                }
            }
            Ty::Alias { ty, .. } => walk(ty, out),
            Ty::Array(item) => walk(item, out),
            Ty::Map(k, v) => {
                walk(k, out);
                walk(v, out);
            }
            Ty::Tuple(items) => items.iter().for_each(|t| walk(t, out)),
            Ty::Record(fields, _) => fields.iter().for_each(|(_, t)| walk(t, out)),
            Ty::Fn(ps, r) => {
                ps.iter().for_each(|t| walk(t, out));
                walk(r, out);
            }
            Ty::Enum { args, .. } => args.iter().for_each(|t| walk(t, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    params.iter().for_each(|t| walk(t, &mut out));
    walk(ret, &mut out);
    out
}

/// A substitution of the type variables of a signature.
pub(crate) type Solution = HashMap<u32, Ty>;

/// Solves the variables of `params` against the concrete types of the arguments. A variable is bound by the first
/// argument that shows it: first by types without holes, then by types with holes.
pub(crate) fn solve(params: &[Ty], concrete: &[Ty]) -> Solution {
    let mut solution = Solution::new();
    for allow_holes in [false, true] {
        for (pattern, ty) in params.iter().zip(concrete) {
            bind(pattern, ty, &mut solution, allow_holes);
        }
    }
    solution
}

/// Binds the variables of `pattern` that `solution` does not have yet, to the parts of `ty`.
pub(crate) fn bind(pattern: &Ty, ty: &Ty, solution: &mut Solution, allow_holes: bool) {
    match (pattern, ty) {
        (Ty::Alias { ty: p, .. }, t) => bind(p, t, solution, allow_holes),
        (p, Ty::Alias { ty: t, .. }) => bind(p, t, solution, allow_holes),
        (Ty::Var(v), t) => {
            if *v != HOLE && !solution.contains_key(v) && (allow_holes || !words::has_hole(t)) {
                solution.insert(*v, t.clone());
            }
        }
        (Ty::Array(p), Ty::Array(t)) => bind(p, t, solution, allow_holes),
        (Ty::Map(pk, pv), Ty::Map(tk, tv)) => {
            bind(pk, tk, solution, allow_holes);
            bind(pv, tv, solution, allow_holes);
        }
        (Ty::Tuple(ps), Ty::Tuple(ts)) if ps.len() == ts.len() => {
            for (p, t) in ps.iter().zip(ts) {
                bind(p, t, solution, allow_holes);
            }
        }
        (Ty::Record(ps, None), Ty::Record(ts, None)) if ps.len() == ts.len() => {
            for ((pl, p), (tl, t)) in ps.iter().zip(ts) {
                if pl == tl {
                    bind(p, t, solution, allow_holes);
                }
            }
        }
        (Ty::Fn(ps, pr), Ty::Fn(ts, tr)) if ps.len() == ts.len() => {
            for (p, t) in ps.iter().zip(ts) {
                bind(p, t, solution, allow_holes);
            }
            bind(pr, tr, solution, allow_holes);
        }
        _ => {}
    }
}

/// The type of a pattern with its solved variables; an unsolved variable (or a hole) is the unit type.
pub(crate) fn instantiate(pattern: &Ty, solution: &Solution) -> Ty {
    match pattern {
        Ty::Var(v) => match solution.get(v) {
            // A solved type holds no variables of the signature, only holes.
            Some(t) => instantiate(t, &Solution::new()),
            None => Ty::Unit,
        },
        Ty::Alias { name, args, ty } => Ty::Alias {
            name: name.clone(),
            args: args.iter().map(|t| instantiate(t, solution)).collect(),
            ty: Box::new(instantiate(ty, solution)),
        },
        Ty::Array(item) => Ty::Array(Box::new(instantiate(item, solution))),
        Ty::Map(k, v) => Ty::Map(Box::new(instantiate(k, solution)), Box::new(instantiate(v, solution))),
        Ty::Tuple(items) => Ty::Tuple(items.iter().map(|t| instantiate(t, solution)).collect()),
        Ty::Record(fields, tail) => {
            Ty::Record(fields.iter().map(|(l, t)| (l.clone(), instantiate(t, solution))).collect(), *tail)
        }
        Ty::Fn(params, ret) => {
            Ty::Fn(params.iter().map(|t| instantiate(t, solution)).collect(), Box::new(instantiate(ret, solution)))
        }
        Ty::Enum { id, name, args } => {
            Ty::Enum { id: *id, name: name.clone(), args: args.iter().map(|t| instantiate(t, solution)).collect() }
        }
        other => other.clone(),
    }
}

/// The type arguments of a native call, as the interpreter passes them (ADR 0036, "Services (M3-06)"): the solved type
/// variables of the signature, then the result type, then the parameter types. `params` and `ret` are the signature (its
/// variables are `Ty::Var`), `arg_tys` the concrete argument types and `call_ret` the type of the call. The JIT passes
/// the same words to the natives as the interpreter does.
pub fn native_type_args(params: &[Ty], ret: &Ty, arg_tys: &[Ty], call_ret: &Ty) -> Vec<&'static kachel_rt::TypeInfo> {
    native_type_tys(params, ret, arg_tys, call_ret).iter().map(kachel_rt::type_info).collect()
}

/// The concrete types of `native_type_args`, as types: the solved type variables, then the result type, then the
/// parameter types (ADR 0047: a monomorphized native call keeps them in its node).
pub fn native_type_tys(params: &[Ty], ret: &Ty, arg_tys: &[Ty], call_ret: &Ty) -> Vec<Ty> {
    let mut solved = solve(params, arg_tys);
    bind(ret, call_ret, &mut solved, false);
    let ret_ty = instantiate(ret, &solved);
    type_vars(params, ret)
        .iter()
        .map(|v| instantiate(&Ty::Var(*v), &solved))
        .chain(std::iter::once(ret_ty))
        .chain(params.iter().map(|p| instantiate(p, &solved)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_solves_its_element_from_the_array_and_the_element() {
        // fn([a], a) -> [a] called on [int] and int: a is int, and the result is [int].
        let (params, ret) = builtin_signature(Builtin::Append).expect("append has a signature");
        let solution = solve(&params, &[Ty::Array(Box::new(Ty::Int)), Ty::Int]);
        assert_eq!(instantiate(&ret, &solution), Ty::Array(Box::new(Ty::Int)));
    }

    #[test]
    fn an_empty_array_takes_its_element_type_from_the_other_argument() {
        // The empty array's element type is a hole (sema's unknown): the element argument tells it.
        let (params, _) = builtin_signature(Builtin::Append).expect("append has a signature");
        let empty = Ty::Array(Box::new(Ty::Var(HOLE)));
        let solution = solve(&params, &[empty, Ty::Str]);
        assert_eq!(instantiate(&params[1], &solution), Ty::Str);
    }

    #[test]
    fn type_vars_are_listed_in_order_of_first_occurrence() {
        let (params, ret) = builtin_signature(Builtin::Min).expect("min has a signature");
        assert_eq!(type_vars(&params, &ret), vec![0]);
    }

    #[test]
    fn print_runs_on_values_not_words() {
        assert!(!runs_on_words(Builtin::Print));
        assert!(runs_on_words(Builtin::Len));
    }
}
