# 0044: Monomorphization, the mono IR and the instance cache (M3-12)

Date: 2026-12-20 · Status: proposed (decided by Claude, for review)

## Context
ADR 0035 decides that every polymorphic function is monomorphized before it is compiled, and that a compiled instance
is cached by a key of its body, its type arguments and its callees. Issue #62 (M3-12) carries this out, together with
closures and function values. The ticket is split in two parts, done one after the other: Part A (this ADR, first
section) makes the mono IR and compiles it; Part B (closures and the cache) gets its own section later.

## Part A decisions

1. **Instances.** An instance is a function item or a lambda of the program with a substitution σ of its type variables.
   The variables of a function are those of its type and of its body, lambdas included (ascending id order). The checker
   puts every body variable in the type of its function, so for a function item this is the variables of its type. An
   instance is keyed by the function and its type arguments (σ in that order); two calls with the same key share one
   instance. A variable that no match binds is `unit`, as in the interpreter (`kachel_rt::subst::close`).
2. **Calls.** A call of a function item gets the instance of the callee's type matched one-way against the concrete
   callee type at the call site (`kachel_rt::subst::matches`, the same match as the interpreter's `callee_subst_in`).
   A function used as a value is an instance the same way (Part B gives it a closure).
3. **Lambdas.** A lambda is an instance of its function with the σ of the instance that creates it. The creating
   instance refers to it with `LambdaInstance { instance, captures }`.
4. **The mono IR is the typed IR.** The mono program is `MonoProgram { instances, global_count, inits, entries,
   components, sources }`. An instance has the function's name, file, parameters, slots and captures, and a body
   whose every expression type is concrete. The IR is the same `Expr` type, with two variants that exist only in mono
   bodies: `Instance(index)` replaces `Function`, `LambdaInstance` replaces `Lambda`. The interpreter never sees them
   (its match arms are unreachable).
5. **Roots.** The initializers that run (sources are not initializers, ADR 0027), the components, and the entries given
   to `monomorphize`. Nothing else is instantiated: an unused generic function has no instance.
6. **Constraints need no dictionaries.** After substitution every operator and native call has concrete types. The JIT
   emits the operation of the concrete type (int or float arithmetic, a native with the `TypeInfo` of the concrete type).
7. **Names.** `name[t1, t2]` in the variable order, or `name` without type variables. The types are printed as the
   checker prints them. Frames of panics and the CLIF dump keep the source name (`Function::name`).
8. **The JIT compiles the mono program only.** `kachel_jit::Compiled::compile(&MonoProgram)` and
   `run_entry(&MonoProgram, entry, out)`; `Compiled::run(entry)` still takes the function of the entry. Cranelift names
   are `kachel_{instance}_{name}`. The "polymorphic function" E0017 is gone: a generic function is compiled at each
   type it is used at.
9. **`kachel dump --stage=mono`.** Text: `; instance NAME` and the body, one expression per line, indented, each
   `head : type`; a blank line between instances. JSON: `{"stage": "mono", "instances": [{"name", "type_args", "body"}]}`
   with the body as one string of lines. Roots are `main` and the initializers. `--function NAME` keeps the instances of
   that function. E0019 lists `clif, mono`; `low` is still not available.
10. **Polymorphic recursion (Claude).** A call whose type arguments nest deeper than 32 levels makes infinitely many
    instances (`fn wrap(n: int, x: a)` calls `wrap(n - 1, (x, n))`). Monomorphization stops there and marks the program
    `refused` with the call's location. The JIT reports it as E0017 "the polymorphic recursion of `NAME`"; the
    interpreter, which only ever sees the depth of the run, still runs it (`run/polymorphic_recursion_annotated` stays in
    `jit_unsupported.txt`). Compiling such a program would need a boxed fallback, which is not planned for M3.
11. **The list.** `run/export_polymorphic`, `run/polymorphic_id` and `run/std_math` pass on the JIT and left
    `jit_unsupported.txt` (104 → 101 case lines). The other M1-04 and M1-08 cases in the list are blocked by tuples,
    records, enums, arrays, lambdas and function values, which are later tickets or Part B.

## Known gaps after Part A
- `ElementKind::Component` keeps its `FnId`: shell programs are refused by the JIT before this matters (M3-24 widens the
  JIT to shells, and the element reference then needs an instance).
- `json.decode` and `state` keep the schema and type text of the generic function. Their instances in generic
  functions are not recomputed. The JIT refuses both until its later tickets.
