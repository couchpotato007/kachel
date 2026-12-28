//! The hash of a function of a mono program, for the instance keys of the JIT (ADR 0044, Part B; ADR 0097).
//!
//! Every part of the function goes into it. The patterns below name all fields, so that a new field does not compile until
//! it is hashed here: a part that is left out would let a program run the code of another function.

use crate::{Arm, Child, Expr, ExprKind, Function, Stmt, StrPart};
use std::hash::{Hash, Hasher};

/// Hashes `func` into `h`. A reference to an instance is hashed as `label(index)`, so that the hash does not depend on the
/// order of the instances.
pub fn hash_function(func: &Function, label: &dyn Fn(usize) -> u64, h: &mut impl Hasher) {
    let Function { name, file, ty, params, slots, captures, capture_tys, body } = func;
    (name, file, ty, params, slots, captures, capture_tys).hash(h);
    expr(body, label, h);
}

fn all(items: &[Expr], label: &dyn Fn(usize) -> u64, h: &mut impl Hasher) {
    items.len().hash(h);
    items.iter().for_each(|e| expr(e, label, h));
}

fn option(e: Option<&Expr>, label: &dyn Fn(usize) -> u64, h: &mut impl Hasher) {
    e.is_some().hash(h);
    if let Some(e) = e {
        expr(e, label, h);
    }
}

fn fields(fields: &[(std::sync::Arc<str>, Expr)], label: &dyn Fn(usize) -> u64, h: &mut impl Hasher) {
    fields.len().hash(h);
    for (name, e) in fields {
        name.hash(h);
        expr(e, label, h);
    }
}

fn expr(e: &Expr, label: &dyn Fn(usize) -> u64, h: &mut impl Hasher) {
    let Expr { ty, span, kind } = e;
    (ty, span, std::mem::discriminant(kind)).hash(h);
    match kind {
        ExprKind::Int(v) | ExprKind::Duration(v) => v.hash(h),
        ExprKind::Float(v) | ExprKind::Length(v) => v.to_bits().hash(h),
        ExprKind::Color(v) => v.hash(h),
        ExprKind::Str(parts) => {
            parts.len().hash(h);
            for part in parts {
                std::mem::discriminant(part).hash(h);
                match part {
                    StrPart::Text(text) => text.hash(h),
                    StrPart::Expr(e) => expr(e, label, h),
                }
            }
        }
        ExprKind::Bool(v) => v.hash(h),
        ExprKind::Unit => {}
        ExprKind::Local(at) | ExprKind::Global(at) | ExprKind::Function(at) | ExprKind::Signal(at) => at.hash(h),
        ExprKind::Instance(instance) => label(*instance).hash(h),
        ExprKind::Lambda { func, captures } => (func, captures).hash(h),
        ExprKind::LambdaInstance { instance, captures } => (label(*instance), captures).hash(h),
        ExprKind::Builtin(builtin) => builtin.hash(h),
        ExprKind::Vector { args } => all(args, label, h),
        ExprKind::Native { native, args, tys } => {
            (native, tys).hash(h);
            all(args, label, h);
        }
        ExprKind::Call { callee, args, tail } => {
            tail.hash(h);
            expr(callee, label, h);
            all(args, label, h);
        }
        ExprKind::InterpCall { function, subst, args, tail } => {
            (function, subst, tail).hash(h);
            all(args, label, h);
        }
        ExprKind::Tuple(items) | ExprKind::Array(items) => all(items, label, h),
        ExprKind::Index { base, index } => {
            expr(base, label, h);
            expr(index, label, h);
        }
        ExprKind::For { pat, iter, body } => {
            pat.hash(h);
            expr(iter, label, h);
            expr(body, label, h);
        }
        ExprKind::Record(items) => fields(items, label, h),
        ExprKind::RecordUpdate { base, fields: items } => {
            expr(base, label, h);
            fields(items, label, h);
        }
        ExprKind::Field { base, label: name } => {
            name.hash(h);
            expr(base, label, h);
        }
        ExprKind::TupleItem { base, index } => {
            index.hash(h);
            expr(base, label, h);
        }
        ExprKind::Neg(e) | ExprKind::Not(e) => expr(e, label, h),
        ExprKind::Binary { op, lhs, rhs } => {
            op.hash(h);
            expr(lhs, label, h);
            expr(rhs, label, h);
        }
        ExprKind::If { cond, then, els } => {
            expr(cond, label, h);
            expr(then, label, h);
            expr(els, label, h);
        }
        ExprKind::While { cond, body } => {
            expr(cond, label, h);
            expr(body, label, h);
        }
        ExprKind::Block { stmts, tail } => {
            stmts.len().hash(h);
            stmts.iter().for_each(|st| stmt(st, label, h));
            option(tail.as_deref(), label, h);
        }
        ExprKind::Variant { enum_id, tag, args } => {
            (enum_id, tag).hash(h);
            all(args, label, h);
        }
        ExprKind::Try { operand, ok_tag } => {
            ok_tag.hash(h);
            expr(operand, label, h);
        }
        ExprKind::Assert { cond, text } => {
            text.hash(h);
            expr(cond, label, h);
        }
        ExprKind::JsonDecode { schema, arg } => {
            schema.hash(h);
            expr(arg, label, h);
        }
        ExprKind::Match { scrutinee, arms } => {
            expr(scrutinee, label, h);
            arms.len().hash(h);
            for Arm { pat, guard, body } in arms {
                pat.hash(h);
                option(guard.as_ref(), label, h);
                expr(body, label, h);
            }
        }
        ExprKind::Element { kind, props, children: items } => {
            kind.hash(h);
            fields(props, label, h);
            children(items, label, h);
        }
        ExprKind::Children(items) => children(items, label, h),
        ExprKind::NewState { value, name, schema, ty } => {
            (name, schema, ty).hash(h);
            expr(value, label, h);
        }
        ExprKind::NewDerived { thunk, name } => {
            name.hash(h);
            expr(thunk, label, h);
        }
    }
}

fn stmt(st: &Stmt, label: &dyn Fn(usize) -> u64, h: &mut impl Hasher) {
    std::mem::discriminant(st).hash(h);
    match st {
        Stmt::Let { slot, value } | Stmt::Assign { slot, value } => {
            slot.hash(h);
            expr(value, label, h);
        }
        Stmt::WriteState { slot, value, name, span } => {
            (slot, name, span).hash(h);
            expr(value, label, h);
        }
        Stmt::Update { slot, root, path, value, span } => {
            (slot, root, path, span).hash(h);
            expr(value, label, h);
        }
        Stmt::Expr(e) | Stmt::Return(e) => expr(e, label, h),
        Stmt::Break | Stmt::Continue => {}
    }
}

fn children(items: &[Child], label: &dyn Fn(usize) -> u64, h: &mut impl Hasher) {
    items.len().hash(h);
    for child in items {
        std::mem::discriminant(child).hash(h);
        match child {
            Child::One(e) => expr(e, label, h),
            Child::Select { select, branches } => {
                expr(select, label, h);
                all(branches, label, h);
            }
            Child::Each { items, key, body, key_span } => {
                key_span.hash(h);
                expr(items, label, h);
                expr(key, label, h);
                expr(body, label, h);
            }
        }
    }
}
