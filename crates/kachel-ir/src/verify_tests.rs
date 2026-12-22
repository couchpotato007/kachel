//! "Verify first" of ADR 0036 "Interpreter (M3-08)": in a polymorphic function, every type variable that an expression of
//! its body mentions also occurs in the function's own type. The interpreter finds the concrete types of a call by matching
//! the callee's type with the caller's substitution, so a variable that is missing from the signature could not be solved.

use crate::interp::{callee_subst_in, concrete_in, CallFrame};
use crate::mono::{body_vars, children, ty_vars};
use crate::{lower, Expr, ExprKind, FnId, Function, Program};
use kachel_rt::subst::Subst;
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
    let dir = std::env::temp_dir().join({
        // One directory per call: the tests run in parallel.
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        format!("kachel-verify-{}-{n}", std::process::id())
    });
    std::fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    std::fs::write(&file, src).expect("the program is written");
    let analysis = analyze(&[Arg { display: "main.kl".into(), path: file }]).expect("the program is read");
    assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
    lower(&analysis)
}

fn function_named<'a>(program: &'a Program, name: &str) -> &'a Function {
    program.functions.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("the program has {name}"))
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

const SRC_CALLS: &str = r#"fn id(v)
  v
end

fn outer(x)
  id(x)
end

pub fn main()
  print(outer(1))
end
"#;

fn function_id(program: &Program, name: &str) -> FnId {
    program.functions.iter().position(|f| f.name == name).expect("the program has the function")
}

/// The callee of the first call of `id` in `e`, in the children's order.
fn callee_to(e: &Expr, id: FnId) -> Option<&Expr> {
    if let ExprKind::Call { callee, .. } = &e.kind {
        if matches!(&callee.kind, ExprKind::Function(f) if *f == id) {
            return Some(callee);
        }
    }
    children(e).into_iter().find_map(|c| callee_to(c, id))
}

/// Calls of a polymorphic function get the substitution that matching their callee's type gives (ADR 0036, "Interpreter
/// (M3-08)"): the caller's substitution is applied to the callee's type first, and a variable that stays open is `unit`.
#[test]
fn a_call_of_a_polymorphic_function_gets_the_matched_substitution() {
    let program = compile(SRC_CALLS);
    let main = function_id(&program, "main");
    let outer = function_id(&program, "outer");
    let id = function_id(&program, "id");
    let root = CallFrame { func: main, instance: 0, subst: Subst::new() };
    // `outer` has the type `fn(x) -> x`: its parameter's variable is what its body's call of `id` is in.
    let outer_ty = &program.functions[outer].ty;
    let Ty::Fn(params, _) = outer_ty else { panic!("outer is a function, found {outer_ty:?}") };
    let Ty::Var(x) = params[0] else { panic!("the parameter of outer is a variable, found {:?}", params[0]) };

    // In the monomorphic `main`, the call of `outer(1)` binds outer's variable to `Int`.
    let call = callee_to(&program.functions[main].body, outer).expect("main calls outer");
    let s = callee_subst_in(&program, &root, outer, &call.ty);
    assert_eq!(s.values().collect::<Vec<_>>(), vec![&Ty::Int]);

    // Inside `outer` with its variable bound to `Int`, the call of `id` binds id's variable to `Int`.
    let inner = CallFrame { func: outer, instance: 1, subst: Subst::from([(x, Ty::Int)]) };
    let call = callee_to(&program.functions[outer].body, id).expect("outer calls id");
    assert_eq!(concrete_in(&inner, &call.ty), Ty::Fn(vec![Ty::Int], Box::new(Ty::Int)));
    let s = callee_subst_in(&program, &inner, id, &call.ty);
    assert_eq!(s.values().collect::<Vec<_>>(), vec![&Ty::Int]);

    // A monomorphic frame uses the callee's type as it is.
    assert_eq!(concrete_in(&root, &call.ty), call.ty);

    // A variable that the caller does not bind stays open in the match, and becomes `unit`.
    let open = Ty::Fn(vec![Ty::Var(x)], Box::new(Ty::Var(x)));
    let s = callee_subst_in(&program, &root, id, &open);
    assert_eq!(s.values().collect::<Vec<_>>(), vec![&Ty::Unit]);
}

/// The props record of a component holds the signal of each prop (ADR 0036, "Interpreter (M3-08)", G6): its type says so,
/// so that a read of a prop's field takes the words of the signal and not a value of the prop's type.
#[test]
fn a_props_record_has_the_signal_of_each_prop_in_its_fields() {
    let program = compile(
        "import \"kachel/style\" as s\n\ncomponent Label({text, size = 14px})\n  Text { text = text, style = [s.text_px(size)] }\nend\n\npub fn main()\n  print(1)\nend\n",
    );
    let label = function_named(&program, "Label");
    let Ty::Fn(params, _) = &label.ty else { panic!("a component is a function of its props record") };
    let Ty::Record(fields, None) = &params[0] else {
        panic!("the props of a component are a closed record, found {:?}", params[0])
    };
    let labels: Vec<&str> = fields.iter().map(|(label, _)| label.as_str()).collect();
    assert_eq!(labels, ["size", "text"]);
    assert!(fields.iter().all(|(_, ty)| *ty == Ty::Signal), "every prop is a signal: {fields:?}");
}
