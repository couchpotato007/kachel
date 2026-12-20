//! Unit tests of the monomorphization (ADR 0044): one instance per function and concrete type arguments, with concrete
//! types in every body, instances reached only from the entries, and lambdas as instances of their creating instance.

use crate::mono::{monomorphize, MonoProgram};
use crate::{Expr, ExprKind, FnId, Program, Ty};
use kachel_sema::{analyze, Arg};

/// Checks `src` and lowers it. `tag` names the temporary directory, so tests that run in parallel do not share a file.
fn program(tag: &str, src: &str) -> Program {
    let dir = std::env::temp_dir().join(format!("kachel-mono-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory");
    let file = dir.join("main.kl");
    std::fs::write(&file, src).expect("the program is written");
    let analysis = analyze(&[Arg {
        display: "main.kl".into(),
        path: file,
    }])
    .expect("the program is read");
    assert!(analysis.diagnostics.is_empty(), "the program checks: {:?}", analysis.diagnostics);
    crate::lower(&analysis)
}

/// The mono program of `src` for its `pub fn main()`.
fn mono(tag: &str, src: &str) -> (Program, MonoProgram) {
    let program = program(tag, src);
    let main = program.main.expect("the program has main");
    let mono = monomorphize(&program, &[main]);
    (program, mono)
}

/// The instances of the function named `name`, in instance order.
fn instances_of<'a>(mono: &'a MonoProgram, name: &str) -> Vec<&'a crate::mono::Instance> {
    mono.instances.iter().filter(|i| i.func.name == name).collect()
}

/// Whether `e` or an expression inside it satisfies `pred`.
fn any_expr(e: &Expr, pred: &dyn Fn(&Expr) -> bool) -> bool {
    if pred(e) {
        return true;
    }
    crate::mono::children(e).into_iter().any(|c| any_expr(c, pred))
}

/// Whether a type has a type variable or an open row anywhere (a body must have none after monomorphization).
fn has_var(ty: &Ty) -> bool {
    kachel_rt::subst::has_var(ty)
}

#[test]
fn a_generic_function_at_two_types_has_one_instance_per_type_argument() {
    let (_, mono) = mono(
        "two-types",
        "fn id(x)\n  x\nend\n\npub fn main()\n  print(id(1))\n  print(id(\"a\"))\nend\n",
    );
    let ids = instances_of(&mono, "id");
    assert_eq!(ids.len(), 2, "one instance per type: {:?}", mono.instances.iter().map(|i| &i.name).collect::<Vec<_>>());
    let names: Vec<&str> = ids.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, ["id[int]", "id[string]"]);
    assert_eq!(ids[0].type_args, vec![Ty::Int]);
    assert_eq!(ids[1].type_args, vec![Ty::Str]);
    assert_eq!(ids[0].func.body.ty, Ty::Int);
    assert_eq!(ids[1].func.body.ty, Ty::Str);
    assert_eq!(ids[0].func.ty, Ty::Fn(vec![Ty::Int], Box::new(Ty::Int)));
}

#[test]
fn a_call_in_a_body_names_the_instance_of_its_callee_and_no_function_is_left() {
    let (_, mono) = mono(
        "callee-ids",
        "fn id(x)\n  x\nend\n\npub fn main()\n  print(id(1))\nend\n",
    );
    let main = mono.instances.iter().find(|i| i.func.name == "main").expect("main is an instance");
    let call = any_expr(&main.func.body, &|e| matches!(e.kind, ExprKind::Call { .. }));
    assert!(call, "main calls id");
    let direct_function = any_expr(&main.func.body, &|e| matches!(e.kind, ExprKind::Function(_)));
    assert!(!direct_function, "a call names an instance, not a function of the program");
    for instance in &mono.instances {
        assert!(!has_var(&instance.func.ty), "{} has no variables in its type", instance.name);
        let mut bad = false;
        crate::mono::walk(&instance.func.body, &mut |e| bad |= has_var(&e.ty));
        assert!(!bad, "{} has no variables in its body", instance.name);
    }
}

#[test]
fn a_constraint_operation_is_concrete_in_each_instance() {
    let (_, mono) = mono(
        "constraint",
        "fn add(a, b)\n  a + b\nend\n\npub fn main()\n  print(add(1, 2))\n  print(add(1.5, 2.0))\nend\n",
    );
    let ints = instances_of(&mono, "add");
    assert_eq!(ints.len(), 2);
    assert_eq!(ints[0].name, "add[int]");
    assert_eq!(ints[1].name, "add[float]");
    assert_eq!(ints[0].func.body.ty, Ty::Int);
    assert_eq!(ints[1].func.body.ty, Ty::Float);
}

#[test]
fn a_row_polymorphic_accessor_is_an_instance_per_record_type() {
    let (_, mono) = mono(
        "row",
        "fn name_of(r)\n  r.name\nend\n\npub fn main()\n  print(name_of({name = \"a\", age = 3}))\n  print(name_of({name = \"b\"}))\nend\n",
    );
    let accessors = instances_of(&mono, "name_of");
    assert_eq!(accessors.len(), 2, "one instance per record type");
    for instance in accessors {
        assert_eq!(instance.func.body.ty, Ty::Str, "the field has the type string in {}", instance.name);
        assert!(!has_var(&instance.func.ty), "the row is closed in {}", instance.name);
    }
}

#[test]
fn a_generic_enum_is_matched_at_its_payload_type() {
    let (_, mono) = mono(
        "enum",
        "enum Box[a]\n  Full(a)\n  Empty\nend\n\nfn unbox(b, d)\n  match b\n    Full(x) => x\n    Empty => d\n  end\nend\n\npub fn main()\n  print(unbox(Full(3), 0))\n  print(unbox(Full(\"a\"), \"z\"))\nend\n",
    );
    let unboxes = instances_of(&mono, "unbox");
    assert_eq!(unboxes.len(), 2);
    assert_eq!(unboxes[0].func.body.ty, Ty::Int);
    assert_eq!(unboxes[1].func.body.ty, Ty::Str);
}

#[test]
fn a_lambda_in_a_generic_function_is_an_instance_of_its_creating_instance() {
    let (program, mono) = mono(
        "lambda",
        "fn adder(n)\n  fn(x) x + n end\nend\n\npub fn main()\n  let f = adder(1)\n  print(f(2))\n  let g = adder(1.5)\n  print(g(2.0))\nend\n",
    );
    let adders = instances_of(&mono, "adder");
    assert_eq!(adders.len(), 2);
    // The lambdas: the instances that capture a value. Each is an instance of the lambda's own function, and its
    // body is concrete at the type of its creating instance.
    let lambdas: Vec<_> = mono.instances.iter().filter(|i| !i.func.captures.is_empty()).collect();
    assert_eq!(lambdas.len(), 2, "one lambda instance per adder instance");
    let mut bodies: Vec<Ty> = lambdas.iter().map(|l| l.func.body.ty.clone()).collect();
    bodies.sort_by_key(|t| format!("{t}"));
    assert_eq!(bodies, [Ty::Float, Ty::Int]);
    for lambda in &lambdas {
        assert!(program.functions[lambda.function].captures.len() == lambda.func.captures.len());
    }
    // The creating instance refers to its lambda instance, not to the lambda of the program.
    for adder in adders {
        let creates = any_expr(&adder.func.body, &|e| matches!(e.kind, ExprKind::LambdaInstance { .. }));
        assert!(creates, "{} creates a lambda instance", adder.name);
    }
}

#[test]
fn a_lambda_records_the_concrete_types_of_its_captures() {
    let (_, mono) = mono(
        "capture-types",
        "fn adder(n)\n  fn(x) x + n end\nend\n\npub fn main()\n  let f = adder(1)\n  print(f(2))\n  let g = adder(1.5)\n  print(g(2.0))\nend\n",
    );
    let lambdas: Vec<_> = mono.instances.iter().filter(|i| !i.func.captures.is_empty()).collect();
    let mut tys: Vec<Ty> = lambdas.iter().flat_map(|l| l.func.capture_tys.iter().cloned()).collect();
    tys.sort_by_key(|t| format!("{t}"));
    assert_eq!(tys, vec![Ty::Float, Ty::Int], "one capture type per capture, each concrete");
    for lambda in &lambdas {
        assert_eq!(lambda.func.capture_tys.len(), lambda.func.captures.len());
    }
}

#[test]
fn mutually_recursive_generic_functions_get_finitely_many_instances() {
    let (_, mono) = mono(
        "mutual",
        "fn ping(x, n)\n  if n == 0 then x else pong(x, n - 1) end\nend\n\nfn pong(x, n)\n  if n == 0 then x else ping(x, n - 1) end\nend\n\npub fn main()\n  print(ping(1, 3))\n  print(ping(\"a\", 2))\nend\n",
    );
    let mut names: Vec<&str> = mono.instances.iter().map(|i| i.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["main", "ping[int]", "ping[string]", "pong[int]", "pong[string]"]);
}

#[test]
fn a_generic_function_that_is_never_called_has_no_instance() {
    let (_, mono) = mono(
        "unused",
        "fn unused(x)\n  x\nend\n\npub fn main()\n  print(1)\nend\n",
    );
    assert!(instances_of(&mono, "unused").is_empty());
    assert!(mono.entries.iter().all(|(_, instance)| mono.instances[*instance].name == "main"));
}

/// ADR 0050, point 1: a polymorphic recursion that grows its types has one dynamic instance per function, with its
/// variables kept, and the growing call is the call the JIT refuses at (`dynamic_call`).
#[test]
fn a_polymorphic_recursion_that_grows_its_types_is_one_dynamic_instance() {
    let (_, mono) = mono(
        "growing",
        "fn wrap(n: int, x: a): string\n  if n == 0 then show(x) else wrap(n - 1, (x, n)) end\nend\n\npub fn main()\n  print(wrap(2, \"s\"))\nend\n",
    );
    assert!(mono.refused.is_none(), "the program is not refused by monomorphization");
    let wraps = instances_of(&mono, "wrap");
    assert_eq!(wraps.len(), 1, "one instance of the dynamic function");
    assert!(wraps[0].dynamic);
    assert_eq!(wraps[0].type_args.len(), 1);
    assert!(matches!(wraps[0].type_args[0], crate::Ty::Var(_)), "its variable is kept");
    let call = mono.dynamic_call.expect("the growing call is recorded");
    assert_eq!(call.function, "wrap");
    assert_eq!(call.span.start.line, 2, "the recursive call, which is the open one");
}

/// The entry of `main` is its instance, and the instance of an entry is found by its function.
#[test]
fn the_entries_are_found_by_their_function() {
    let program = program("entries", "pub fn main()\n  print(1)\nend\n");
    let main: FnId = program.main.expect("main");
    let mono = monomorphize(&program, &[main]);
    let instance = mono.entry(main).expect("main is an entry");
    assert_eq!(mono.instances[instance].name, "main");
}

/// The `(slot, type)` of each call of a local in `e`, in source order.
fn local_callees(e: &Expr) -> Vec<(usize, Ty)> {
    let mut out = Vec::new();
    crate::mono::walk(e, &mut |x| {
        if let ExprKind::Call { callee, .. } = &x.kind {
            if let ExprKind::Local(slot) = callee.kind {
                out.push((slot, callee.ty.clone()));
            }
        }
    });
    out
}

/// The number of `let` statements in the blocks of an instance's body (its lambdas are other instances).
fn top_lets(instance: &crate::mono::Instance) -> usize {
    let mut lets = 0;
    crate::mono::walk(&instance.func.body, &mut |e| {
        if let ExprKind::Block { stmts, .. } = &e.kind {
            lets += stmts.iter().filter(|s| matches!(s, crate::Stmt::Let { .. })).count();
        }
    });
    lets
}

#[test]
fn a_let_polymorphic_lambda_has_one_copy_and_one_instance_per_use_type() {
    let (_, mono) = mono(
        "let-split",
        "pub fn main()\n  let pair_id = fn(x) x end\n  print(pair_id(1))\n  print(pair_id(\"b\"))\nend\n",
    );
    let main = mono.instances.iter().find(|i| i.name == "main").expect("main");
    assert_eq!(top_lets(main), 2, "one copy of the let per use type");
    let calls = local_callees(&main.func.body);
    assert_eq!(calls.len(), 2);
    assert_ne!(calls[0].0, calls[1].0, "each use reads its own copy");
    assert_eq!(calls[0].1, Ty::Fn(vec![Ty::Int], Box::new(Ty::Int)));
    assert_eq!(calls[1].1, Ty::Fn(vec![Ty::Str], Box::new(Ty::Str)));
    let lambdas: Vec<_> = mono.instances.iter().filter(|i| i.func.captures.is_empty() && i.func.params == 1).collect();
    let mut types: Vec<Ty> = lambdas.iter().map(|i| i.func.ty.clone()).collect();
    types.sort_by_key(|t| format!("{t}"));
    assert_eq!(
        types,
        [Ty::Fn(vec![Ty::Int], Box::new(Ty::Int)), Ty::Fn(vec![Ty::Str], Box::new(Ty::Str))],
        "one lambda instance per use type, each concrete"
    );
    for instance in &mono.instances {
        assert!(!has_var(&instance.func.ty), "{} has no variables in its type", instance.name);
        let mut bad = false;
        crate::mono::walk(&instance.func.body, &mut |e| bad |= has_var(&e.ty));
        assert!(!bad, "{} has no variables in its body", instance.name);
    }
    assert!(mono.refused.is_none(), "the program is not refused");
}

#[test]
fn a_let_polymorphic_lambda_used_at_one_type_is_one_copy_at_that_type() {
    let (_, mono) = mono("let-once", "pub fn main()\n  let id = fn(x) x end\n  print(id(2))\nend\n");
    let main = mono.instances.iter().find(|i| i.name == "main").expect("main");
    assert_eq!(top_lets(main), 1);
    let calls = local_callees(&main.func.body);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1, Ty::Fn(vec![Ty::Int], Box::new(Ty::Int)));
    let lambda = mono.instances.iter().find(|i| i.func.captures.is_empty() && i.func.params == 1).expect("the lambda");
    assert_eq!(lambda.func.ty, Ty::Fn(vec![Ty::Int], Box::new(Ty::Int)));
}

#[test]
fn a_let_polymorphic_lambda_in_a_generic_function_is_copied_per_instance() {
    let (_, mono) = mono(
        "let-generic",
        "fn show_both(x)\n  let id = fn(y) y end\n  print(id(1))\n  print(id(x))\nend\n\npub fn main()\n  show_both(\"a\")\n  show_both(2)\nend\n",
    );
    // `show_both[string]` uses `id` at int and string: two copies. `show_both[int]` uses it at int only: one copy.
    let mut counts: Vec<usize> = instances_of(&mono, "show_both").iter().map(|i| top_lets(i)).collect();
    counts.sort_unstable();
    assert_eq!(counts, [1, 2], "copies per instance of show_both");
    assert!(mono.refused.is_none());
}

#[test]
fn a_let_polymorphic_lambda_captured_by_a_lambda_is_refused_for_now() {
    let (_, mono) = mono(
        "let-captured",
        "pub fn main()\n  let pair_id = fn(x) x end\n  let twice = fn() pair_id(1) end\n  print(twice())\nend\n",
    );
    let refused = mono.refused.expect("the program is refused");
    assert_eq!(refused.kind, crate::mono::RefusalKind::PolymorphicLocal);
}

/// A polymorphic recursion whose types grow is a dynamic component (ADR 0050, point 1): its instances are marked.
#[test]
fn a_polymorphic_recursion_that_grows_its_types_is_marked_dynamic() {
    let (_, mono) = mono(
        "dyn-growing",
        "fn wrap(n: int, x: a): string\n  if n == 0 then show(x) else wrap(n - 1, (x, n)) end\nend\n\npub fn main()\n  print(wrap(2, \"s\"))\nend\n",
    );
    let wraps = instances_of(&mono, "wrap");
    assert!(!wraps.is_empty(), "wrap has instances");
    assert!(wraps.iter().all(|i| i.dynamic), "every instance of the growing recursion is dynamic");
    assert!(instances_of(&mono, "main").iter().all(|i| !i.dynamic), "main is not dynamic");
}

/// A cycle that only renames the caller's variables, or calls at a type without variables, is not dynamic: its instances
/// are the same as before (ADR 0050, point 5).
#[test]
fn a_recursion_without_growing_types_is_not_dynamic() {
    let (_, mono) = mono(
        "dyn-static",
        "fn ping(x, n)\n  if n == 0 then x else pong(x, n - 1) end\nend\n\nfn pong(x, n)\n  if n == 0 then x else ping(x, n - 1) end\nend\n\nfn count(n: int, x: a): string\n  if n == 0 then show(x) else count(n - 1, show(x)) end\nend\n\npub fn main()\n  print(ping(1, 3))\n  print(ping(\"a\", 2))\n  print(count(2, 1))\nend\n",
    );
    assert!(mono.instances.iter().all(|i| !i.dynamic), "no instance is dynamic");
    assert!(mono.refused.is_none(), "the program is not refused");
}
