//! The interpreter's side of the natives of `kachel-rt` (ADR 0036, "Natives (M3-05)"). For a call of a native it solves the
//! type variables of the native's signature from the concrete types of the call (ADR 0036, "Interpreter (M3-08)"),
//! converts the arguments that are not words yet to the runtime layout, runs the native, and keeps the result as words.
//! A native that calls a closure does so through `RtCtx::call`, which runs the closure in the interpreter.

use std::collections::HashMap;

use kachel_diag::Span;
use kachel_rt::{self as rt, NativeFn, Owned, RtCtx, TypeInfo, OK, PANIC};
use kachel_sema::{Builtin, Ty};

use crate::interp::{Flow, Machine, Value};
use crate::rt_conv::{self, Unsupported, HOLE};
use crate::Program;

/// The parameter types and the result type of a native, with its type variables as `Ty::Var`.
pub(crate) struct Signature<'s> {
    pub params: &'s [Ty],
    pub ret: &'s Ty,
}

/// The signature of a built-in that runs on the runtime layout (`kachel_rt::natives::builtin_fn`).
pub(crate) fn builtin_signature(builtin: Builtin) -> Option<(Vec<Ty>, Ty)> {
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
        Builtin::Print | Builtin::Assert | Builtin::Panic => return None,
    })
}

/// Whether the built-in `builtin` runs on the runtime layout through the bridge below: its arguments are passed as words.
/// The others (`print`, `assert`, `panic`) take their arguments as values.
pub(crate) fn runs_on_words(builtin: Builtin) -> bool {
    kachel_rt::natives::builtin_fn(builtin).is_some() && builtin_signature(builtin).is_some()
}

/// The text of a value as `show` gives it (a string at the top as it is), or as `show_nested` gives it: inside a
/// compound value, every string is quoted.
pub(crate) fn show_value(value: &Value, program: &Program, nested: bool) -> String {
    let ty = rt_conv::infer(value, program).unwrap_or_else(unsupported);
    let owned = rt_conv::to_rt(value, &ty, program).unwrap_or_else(unsupported);
    if nested {
        kachel_rt::value_ops::show_nested(&ty, owned.words())
    } else {
        kachel_rt::value_ops::show(&ty, owned.words())
    }
}

/// Calls `native` with `args` at `span`, the call of the interpreter. The result is the value the native returns.
///
/// The types come from the call expression, not from the values (ADR 0036, "Interpreter (M3-08)"): `arg_tys` are the
/// concrete types of the arguments and `ret` the concrete type of the call. An empty container has no element to tell
/// its type, so a value inference would leave it unknown.
pub(crate) fn call(
    machine: &mut Machine<'_>,
    native: NativeFn,
    sig: Signature<'_>,
    args: Vec<Value>,
    arg_tys: &[Ty],
    ret: &Ty,
    span: &Span,
) -> Result<Value, Flow> {
    let program = machine.program;
    let mut solved = solve(sig.params, arg_tys);
    bind(sig.ret, ret, &mut solved, false);
    let owned_args: Vec<Owned> = args
        .iter()
        .zip(sig.params)
        .map(|(value, param)| rt_conv::to_rt(value, &instantiate(param, &solved), program).unwrap_or_else(unsupported))
        .collect();
    let words: Vec<u64> = owned_args.iter().flat_map(|o| o.words().iter().copied()).collect();
    let ret_ty = instantiate(sig.ret, &solved);
    let ret_info = rt::type_info(&ret_ty);
    // The type arguments, then the result type, then the parameter types (ADR 0036, "Services (M3-06)").
    let tys: Vec<&'static TypeInfo> = type_vars(sig.params, sig.ret)
        .iter()
        .map(|v| rt::type_info(&instantiate(&Ty::Var(*v), &solved)))
        .chain(std::iter::once(ret_info))
        .chain(sig.params.iter().map(|p| rt::type_info(&instantiate(p, &solved))))
        .collect();
    let mut ret = vec![0u64; ret_info.layout().words()];

    let mut host = Host {
        rt: RtCtx { call: Some(call_back), ..RtCtx::default() },
        // SAFETY: the machine outlives this call, and the native reaches it only through the callback, while this frame
        // holds no other use of it.
        machine: unsafe { std::mem::transmute::<*mut Machine<'_>, *mut Machine<'static>>(machine as *mut Machine<'_>) },
        span: *span,
        pending: None,
    };
    // SAFETY: `host.rt` is a valid context with the callback; `tys` has one entry per type variable, `words` the words
    // of the parameters, and `ret` room for the result (its size is the layout of the result type).
    let code = unsafe { native(&mut host.rt, tys.as_ptr(), words.as_ptr(), ret.as_mut_ptr()) };
    drop(owned_args);
    if let Some(flow) = host.pending.take() {
        return Err(flow);
    }
    if code == PANIC {
        let panic = host.rt.panic.take().expect("a native that returns PANIC has set its panic");
        return Err(machine.fail(panic.code, &panic.message, *span));
    }
    debug_assert_eq!(code, OK);
    // The result stays words (ADR 0036, "Interpreter (M3-08)", G4): a read of it at its type is a `legacy` read.
    Ok(Value::Rt(Owned::new(ret, ret_info)))
}

/// What a native sees behind its context: the `RtCtx` first (the callback gets the host back from it), then the machine
/// that runs the closures, the span of the call, and the flow of a closure that panicked.
#[repr(C)]
struct Host {
    rt: RtCtx,
    machine: *mut Machine<'static>,
    span: Span,
    pending: Option<Flow>,
}

/// The callback of `RtCtx::call`: runs the closure `closure` in the interpreter.
///
/// # Safety
/// `ctx` is the `rt` field of a `Host` of `call` above, and the arguments follow `kachel_rt::CallHook`.
unsafe extern "C" fn call_back(ctx: *mut RtCtx, closure: u64, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32 {
    // SAFETY: `RtCtx` is the first field of the `repr(C)` `Host`, which `call` made.
    let host = &mut *(ctx as *mut Host);
    match host.call_closure(closure, tys, args, ret) {
        Ok(()) => OK,
        Err(flow) => {
            host.pending = Some(flow);
            host.rt.panicking = 1;
            PANIC
        }
    }
}

impl Host {
    /// Runs the closure object `closure` (borrowed) with the parameter words `args` and the result type of `tys` (ADR
    /// 0036, "Interpreter (M3-08)", G5): a function of the program runs with the substitution of its instance and its
    /// captures, and a built-in runs with the types the native passed.
    fn call_closure(&mut self, closure: u64, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> Result<(), Flow> {
        // SAFETY: the machine is the one that runs the native, and the native does not use it while the callback runs.
        let machine = unsafe { &mut *self.machine };
        let program = machine.program;
        // The function value is shared for the call (its references are given back when it ends).
        let fn_info = rt::type_info(&Ty::Fn(Vec::new(), Box::new(Ty::Unit)));
        let function = rt::share_words(&[closure], fn_info);
        let named = rt_conv::named_of(&function);
        let arity = match &named {
            rt_conv::Named::Builtin(b) => builtin_arity(*b),
            rt_conv::Named::Closure { func, .. } => program.functions[*func].params,
        };
        // SAFETY: the native passes one type per parameter, then the result type (`kachel_rt::CallHook`).
        let sig = unsafe { std::slice::from_raw_parts(tys, arity + 1) };
        let param_tys: Vec<Ty> = sig[..arity].iter().map(|t| t.ty().clone()).collect();
        let ret_ty = sig[arity].ty().clone();
        let words: usize = sig[..arity].iter().map(|t| t.layout().words()).sum();
        // SAFETY: the native passes the words of the parameters, `words` of them.
        let arg_words = unsafe { std::slice::from_raw_parts(args, words) };
        let mut values = Vec::with_capacity(arity);
        let mut at = 0;
        for info in &sig[..arity] {
            let n = info.layout().words();
            values.push(Value::Rt(rt::share_words(&arg_words[at..at + n], info)));
            at += n;
        }
        let result = match named {
            rt_conv::Named::Builtin(b) => {
                let values: Vec<Value> = values.into_iter().zip(&param_tys).map(|(v, t)| machine.legacy(v, t)).collect();
                machine.builtin(b, values, &param_tys, &ret_ty, &self.span)
            }
            rt_conv::Named::Closure { func, subst, env } => {
                let env: Vec<Value> = env.into_iter().map(Value::Rt).collect();
                machine.invoke(func, values, subst, &env, Some(self.span))
            }
        }?;
        drop(function);
        let owned = rt_conv::to_rt(&result, &ret_ty, program).unwrap_or_else(unsupported);
        for (i, word) in owned.into_words().into_iter().enumerate() {
            // SAFETY: `ret` has room for the words of the result, which the native sized from the result type.
            unsafe { *ret.add(i) = word };
        }
        Ok(())
    }
}

/// The number of arguments of a built-in used as a value. `print`, `assert` and `panic` take one argument; the others
/// have a signature (`builtin_signature`).
fn builtin_arity(builtin: Builtin) -> usize {
    builtin_signature(builtin).map_or(1, |(params, _)| params.len())
}

/// The type variables of a signature in the order of their first occurrence (parameters, then the result), without
/// holes. The natives take their type arguments in this order.
fn type_vars(params: &[Ty], ret: &Ty) -> Vec<u32> {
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
type Solution = HashMap<u32, Ty>;

/// Solves the variables of `params` against the concrete types of the arguments. A variable is bound by the first
/// argument that shows it: first by types without holes, then by types with holes.
fn solve(params: &[Ty], concrete: &[Ty]) -> Solution {
    let mut solution = Solution::new();
    for allow_holes in [false, true] {
        for (pattern, ty) in params.iter().zip(concrete) {
            bind(pattern, ty, &mut solution, allow_holes);
        }
    }
    solution
}

fn bind(pattern: &Ty, ty: &Ty, solution: &mut Solution, allow_holes: bool) {
    match (pattern, ty) {
        (Ty::Alias { ty: p, .. }, t) => bind(p, t, solution, allow_holes),
        (p, Ty::Alias { ty: t, .. }) => bind(p, t, solution, allow_holes),
        (Ty::Var(v), t) => {
            if *v != HOLE && !solution.contains_key(v) && (allow_holes || !rt_conv::has_hole(t)) {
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
fn instantiate(pattern: &Ty, solution: &Solution) -> Ty {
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

/// A value the layout does not cover reaches a native: an internal error, as the layout is total for the values of
/// programs that do not use elements or signals.
fn unsupported<T>(e: Unsupported) -> T {
    panic!("internal error: {e}")
}
