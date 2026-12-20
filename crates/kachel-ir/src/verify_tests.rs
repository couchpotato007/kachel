//! "Verify first" of ADR 0036 "Interpreter (M3-08)": in a polymorphic function, every type variable that an expression of
//! its body mentions also occurs in the function's own type. The interpreter finds the concrete types of a call by matching
//! the callee's type with the caller's substitution, so a variable that is missing from the signature could not be solved.

use crate::{lower, Arm, Child, Expr, ExprKind, Function, Program, Stmt, StrPart};
use kachel_sema::{analyze, Arg, Ty};
use std::collections::BTreeSet;

const SRC: &str = r#"enum Box[a]
  Full(a)
  Empty
end

fn twice(f, x)
  f(f(x))
end

fn unbox(b, d)
  match b
    Full(v) => v
    Empty => d
  end
end

fn wrap(x)
  let g = fn() x end
  g()
end

fn get_name(r)
  r.name
end

fn first_or(xs, d)
  if len(xs) > 0 then xs[0] else d end
end

pub fn main()
  print(twice(fn(n) n + 1 end, 1))
end
"#;

fn compile(src: &str) -> Program {
    let dir = std::env::temp_dir().join(format!("kachel-verify-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    std::fs::write(&file, src).expect("the program is written");
    let analysis = analyze(&[Arg {
        display: "main.kl".into(),
        path: file,
    }])
    .expect("the program is read");
    assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
    lower(&analysis)
}

/// The variables of a type, row tails included.
fn ty_vars(ty: &Ty, out: &mut BTreeSet<u32>) {
    match ty {
        Ty::Var(v) => {
            out.insert(*v);
        }
        Ty::Fn(params, ret) => {
            params.iter().for_each(|p| ty_vars(p, out));
            ty_vars(ret, out);
        }
        Ty::Tuple(items) => items.iter().for_each(|t| ty_vars(t, out)),
        Ty::Record(fields, tail) => {
            fields.iter().for_each(|(_, t)| ty_vars(t, out));
            out.extend(*tail);
        }
        Ty::Enum { args, .. } => args.iter().for_each(|t| ty_vars(t, out)),
        Ty::Alias { args, ty, .. } => {
            args.iter().for_each(|t| ty_vars(t, out));
            ty_vars(ty, out);
        }
        Ty::Array(t) => ty_vars(t, out),
        Ty::Map(k, v) => {
            ty_vars(k, out);
            ty_vars(v, out);
        }
        _ => {}
    }
}

/// The expressions directly inside `e` (a lambda's body is reached through the program, not here).
fn children(e: &Expr) -> Vec<&Expr> {
    match &e.kind {
        ExprKind::Str(parts) => parts
            .iter()
            .filter_map(|p| match p {
                StrPart::Value(x) => Some(x),
                StrPart::Text(_) => None,
            })
            .collect(),
        ExprKind::Call { callee, args } => std::iter::once(&**callee).chain(args).collect(),
        ExprKind::Native { args, .. } | ExprKind::Tuple(args) | ExprKind::Array(args) | ExprKind::Variant { args, .. } => {
            args.iter().collect()
        }
        ExprKind::Index { base, index } => vec![&**base, &**index],
        ExprKind::For { iter, body, .. } => vec![&**iter, &**body],
        ExprKind::Record(fields) => fields.iter().map(|(_, x)| x).collect(),
        ExprKind::RecordUpdate { base, fields } => std::iter::once(&**base).chain(fields.iter().map(|(_, x)| x)).collect(),
        ExprKind::Field { base, .. } | ExprKind::TupleItem { base, .. } => vec![&**base],
        ExprKind::Neg(x) | ExprKind::Not(x) => vec![&**x],
        ExprKind::Binary { lhs, rhs, .. } => vec![&**lhs, &**rhs],
        ExprKind::If { cond, then, els } => vec![&**cond, &**then, &**els],
        ExprKind::While { cond, body } => vec![&**cond, &**body],
        ExprKind::Block { stmts, tail } => {
            let mut out: Vec<&Expr> = stmts.iter().flat_map(stmt_exprs).collect();
            out.extend(tail.iter().map(|t| &**t));
            out
        }
        ExprKind::Try { operand, .. } => vec![&**operand],
        ExprKind::Assert { cond, .. } => vec![&**cond],
        ExprKind::JsonDecode { arg, .. } => vec![&**arg],
        ExprKind::Match { scrutinee, arms } => {
            let mut out = vec![&**scrutinee];
            for Arm { guard, body, .. } in arms {
                out.extend(guard.iter());
                out.push(body);
            }
            out
        }
        ExprKind::Element { props, children, .. } => {
            let mut out: Vec<&Expr> = props.iter().map(|(_, x)| x).collect();
            out.extend(children.iter().flat_map(child_exprs));
            out
        }
        ExprKind::Children(children) => children.iter().flat_map(child_exprs).collect(),
        ExprKind::NewState { value, .. } => vec![&**value],
        ExprKind::NewDerived { thunk, .. } => vec![&**thunk],
        _ => Vec::new(),
    }
}

fn stmt_exprs(s: &Stmt) -> Vec<&Expr> {
    match s {
        Stmt::Let { value, .. } | Stmt::Assign { value, .. } | Stmt::WriteState { value, .. } | Stmt::Update { value, .. } => {
            vec![value]
        }
        Stmt::Expr(e) | Stmt::Return(e) => vec![e],
        Stmt::Break | Stmt::Continue => Vec::new(),
    }
}

fn child_exprs(c: &Child) -> Vec<&Expr> {
    match c {
        Child::One(e) => vec![&**e],
        Child::Select { select, branches } => std::iter::once(&**select).chain(branches).collect(),
        Child::Each { items, key, body, .. } => vec![&**items, &**key, &**body],
    }
}

/// Every variable of the body of `f`, and of the lambdas it creates (their bodies share the variables of `f`).
fn body_vars(program: &Program, e: &Expr, out: &mut BTreeSet<u32>) {
    ty_vars(&e.ty, out);
    if let ExprKind::Lambda { func, .. } = &e.kind {
        body_vars(program, &program.functions[*func].body, out);
    }
    for child in children(e) {
        body_vars(program, child, out);
    }
}

fn function_named<'a>(program: &'a Program, name: &str) -> &'a Function {
    program
        .functions
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("the program has {name}"))
}

#[test]
fn every_variable_of_a_polymorphic_body_occurs_in_its_function_type() {
    let program = compile(SRC);
    for name in ["twice", "unbox", "wrap", "get_name", "first_or"] {
        let f = function_named(&program, name);
        let mut signature = BTreeSet::new();
        ty_vars(&f.ty, &mut signature);
        assert!(!signature.is_empty(), "{name} is polymorphic: {:?}", f.ty);
        let mut used = BTreeSet::new();
        body_vars(&program, &f.body, &mut used);
        assert!(
            used.is_subset(&signature),
            "{name}: the body mentions {used:?}, its type {:?} has {signature:?}",
            f.ty
        );
    }
}

#[test]
fn a_generic_enum_has_its_parameters_and_payload_types_in_them() {
    let program = compile(SRC);
    let def = program.enums.iter().find(|e| e.name == "Box").expect("the program has Box");
    assert_eq!(def.params.len(), 1);
    let (name, payload) = &def.variants[0];
    assert_eq!(name, "Full");
    assert_eq!(payload, &vec![Ty::Var(def.params[0])]);
    assert!(def.variants[1].1.is_empty());
}
