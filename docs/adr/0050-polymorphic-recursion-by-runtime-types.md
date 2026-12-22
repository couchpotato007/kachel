# 0050: Polymorphic recursion on the JIT by runtime types

Status: accepted (decided by the user: run it like Rust's `dyn` instead of forbidding it; then, on 2026-12-20, run the
dynamic components in the interpreter, see "Amendment"); the details are proposed by Claude, accepted by the user 2026-12-20

## Context

ADR 0044 monomorphizes every function before the JIT compiles it. A polymorphically recursive function (one that calls
itself, or a member of its strongly connected component, at a type that grows, e.g. `fn wrap(x: a, n: int)` calling
`wrap((x, x), n - 1)`) has no finite set of instances, so mono refuses it at type depth 32 (E0017). The interpreter runs
it, because it carries the substitution at run time. The options were to forbid it in sema, to fall back to runtime
types in the JIT, or to keep it as a permanent exception. The user chose the runtime-type fallback, in the way Rust
runs a `dyn Trait`: one compiled body, and the type behind a value described at run time.

## Decision

1. **No syntax.** Unlike Rust's `dyn`, nothing is written in the program. Mono detects polymorphic recursion statically:
   in a strongly connected component of functions, a call to a member whose substitution is not a renaming of the
   caller's own type variables. Such a component is compiled *dyn*; every other function is monomorphized as before.
2. **One body per component member, type variables at run time.** A dyn function takes, before its ordinary
   parameters, one `&'static TypeInfo` per type variable — the same `tys` the native ABI already passes (ADR 0036,
   M3-05). A call inside the component builds the callee's `TypeInfo`s from the caller's (e.g. `(a, a)` from `a`)
   through a runtime helper that interns them (`TypeInfo` is interned by type, so the same type gives the same
   pointer). A call from monomorphic code passes interned constants.
3. **Uniform values.** Inside dyn code a value whose type involves a type variable is one word: the value itself when
   its concrete layout is one word, else a pointer to a `Boxed` object holding its words. Boxing and unboxing happen at
   the boundary, where the concrete type is known. Heap layouts do not change: an array of `(int, int)` stores two words
   per element everywhere; dyn code reads and writes elements with the width from the `TypeInfo`.
4. **Operations through the type.** Equality, order, `show`, hashing map keys, retain and release of a value of a
   type-variable type go through `kachel-rt` (`value_ops`, the descriptor masks) with its `TypeInfo`, the vtable of this
   scheme. Operations on known types inside dyn code stay inline.
5. **Cost.** Only dyn components pay; `kachel dump --stage=mono` marks them, so an agent can see which functions run on
   runtime types.
6. **Interpreter unchanged.** It stays the oracle; `run/polymorphic_recursion_annotated` and the LANGUAGE.md block
   with `wrap` must pass on the JIT, and `jit_unsupported.txt` can then become empty (M3-24).

## Consequences

- No program the interpreter runs is refused by the JIT for its types; E0017 "the polymorphic recursion of `NAME`"
  goes away.
- A second calling convention exists inside the JIT (type parameters and uniform words), limited to dyn components.
- Closures created inside dyn code capture uniform words and the `TypeInfo`s they need.

## Implementation

Status of M3-28 (#81): the first version below (81-C, 8d58c06) is superseded by the amendment; its state is described in
"Implementation of the amendment" at the end of this document.

Done:
- **Detection (point 1).** `kachel_ir::mono` finds the dynamic components by a Tarjan pass over the call graph of the
  generic functions (`dynamic_functions`). An edge is *growing* when the callee's type arguments, matched at the call
  site, contain a type variable inside a type constructor (`(a, int)`, `[a]`). A function of a strongly connected
  component with a growing edge is dynamic; its lambdas are dynamic with it. `Instance::dynamic` carries the mark.
  `kachel dump --stage=mono` prints `; instance NAME dynamic`, and `"dynamic": true` in the JSON, for those instances
  only (golden `dump/mono_dynamic`).
- **Deviation (detection).** Point 1 says "not a renaming of the caller's variables". That also flags finite cycles
  such as `f[a]` calling `f[string]`, which would move the instances of programs that mono handles. The implemented
  rule flags only the cycles that can grow, a superset of the infinite ones; a finite cycle keeps its instances.
- **Runtime helpers (points 2 and 3, the helpers only).** `kachel_rt::uniform`: `type_info_applied(ctor, params, args)`
  interns the `TypeInfo` of a constructor applied to argument infos; `box_words` and `unbox_words` convert a value of a
  given `TypeInfo` to one uniform word and back (the value itself for one word, zero for no words, else a boxed object).

- **One instance per dynamic function (81-C, point 1, commit 8d58c06).** `instance` gives a dynamic instance the identity
  substitution over the variables of the function (`vars_of`), so its types keep `Ty::Var` (`close_in` replaces
  `subst::close` in a dynamic body) and it is keyed by the function alone. A call that is not closed (its type arguments
  still have a variable of the caller, as in `wrap(n - 1, (x, n))`) makes a dynamic instance too, so a non-dynamic callee
  that dynamic code calls at an open type gets an identity instance as well. The dynamic dump shows `f[_]` (the type's
  `Display` of a variable), one instance for each function.
- **The JIT refuses dynamic code as a whole for now.** `MonoProgram::dynamic_call` is the first call that makes a
  dynamic instance, preferably an open one (the growing recursion, with the span of golden `run/backend_*_unsupported`).
  `compile` refuses with the E0017 text of the depth refusal, so the E0017 fixtures keep their goldens; the test-only
  switch of point 5 is not needed until dynamic code compiles.

Not done (what is left of M3-28, 81-C points 2 to 7 and 81-D):
- The JIT compiles such instances: hidden `TypeInfo` parameters (one per variable, in `type_args` order), one uniform word
  for each parameter or result whose type has a variable, and a call from concrete code that boxes its arguments. The
  `TypeInfo` of an expression type with variables is built at run time (`type_info_applied`) from the frame's infos.
  Lambdas, equality, order, `show`, map keys and retain/release of variable-typed values go through `kachel_rt`.
- The E0017 fixtures (`run/backend_both_unsupported`, `run/backend_jit_unsupported`) keep their goldens only after a
  test-only switch that refuses the program in the JIT (point 4), which is not written.
- Leak tests with a mutation check (point 5), `jit_unsupported.txt` and `JIT_SKIPPED` (`language_md.rs`) still list the
  `wrap` program.

## Amendment: dynamic components run in the interpreter (decided by the user)

Two runs of the compiled scheme above (points 2–4) got only the detection and the helpers done: uniform words reach
through the whole JIT lowering. The user decided the smaller way, which keeps the direction (types at run time):

1. Mono keeps detecting dynamic components (`dynamic_functions`, only growing cycles). It makes **no** instance of a
   dynamic function. A call from monomorphic code to a dynamic function is lowered in the mono IR as an interpreter
   call: the callee's `FnId` and the call's concrete substitution σ (always concrete at that boundary).
2. The JIT compiles such a call as a call of a runtime helper (`kachel_jit_interp_call`): it converts the argument
   words to `Owned` (the shared kachel-rt layout, ADR 0036), runs the function on the interpreter with σ (the
   interpreter carries σ per frame, M3-08), and writes the result words back. Everything the dynamic function calls
   runs on the interpreter too.
3. The interpreter call shares the run's output, its session state (signals, scheduler) when there is one, the depth
   counter (E0506 counts both kinds of frames) and the panic path: a panic in interpreted code becomes the JIT's
   pending panic with the interpreter's frames, so the trace equals the interpreter-only run.
4. `kachel dump --stage=mono` marks the interpreter calls; an agent sees which code runs interpreted.
5. Points 2–4 of the Decision (hidden `TypeInfo` parameters, uniform words in compiled code) are not built.
   `kachel_rt::uniform` stays for a later compiled scheme or is removed if unused (M3-24 decides).

## Implementation of the amendment (M3-28, #81)

Done (the M3-28 commits after the amendment):

- **Mono.** `dynamic_functions` returns the dynamic set and the first growing call (`MonoProgram::polymorphic_recursion`).
  There is no instance of a dynamic function, and `Instance::dynamic` is gone. A call of one from monomorphic code is
  `ExprKind::InterpCall { function, subst, args, tail }`, with the closed substitution. `kachel dump --stage=mono` shows it
  as `interp call FN [types]`. `MonoProgram::program` is the program the instances were made from (an `Rc`, cloned once).
- **Interpreter.** `kachel_ir::call_from_compiled` runs a function with a substitution on a `Machine` that borrows the
  output and the session state (`SessionSlot::Borrowed`) and starts with the frames of the compiled code below it
  (`Machine::depth`, so E0506 counts both kinds). `DetachedSession` is the session of a run without one.
- **JIT.** `kachel_jit_interp_call` shares the argument words as `Owned`, copies the globals the interpreter reads (the
  words of each global, not the sources), and writes the result words back. A panic is pending with the interpreter's
  frames; the call adds its own frame, or none for a tail call (SPEC 7). Argument objects are released after the call.
  The depth check of the call is the JIT's own (`enter_depth`, `leave_depth`).
- **E0017.** The refusal is gone. `KACHEL_JIT_REFUSE_POLYMORPHIC_RECURSION`, read only by the JIT's compile step, restores it
  for the fixtures `run/backend_both_unsupported` and `run/backend_jit_unsupported` (their `env` files).
- **Stack.** `kachel_jit::PROGRAM_STACK` is 512 MiB (it was 64 MiB): a dynamic recursion of 19000 frames overflowed it,
  since the interpreter's frames are larger than the compiled ones. The stack is reserved, not committed.
- **Tests.** `polymorphic_recursion_annotated` leaves `jit_unsupported.txt` (now empty) and `JIT_SKIPPED` is empty.
  New goldens: `run/dynamic_panic`, `run/dynamic_records_options`, `run/dynamic_calls_monomorphic`, `run/dynamic_both`,
  `run/dynamic_overflow` (E0506 at the same frame on both backends), `render/dynamic_in_component`. The unit test
  `interp_call_tests` counts the objects of the session's thread through a dynamic call with strings and a panic; a
  mutation that skips the release of the arguments fails it (2 objects left), and the code is restored.

Not done, so the JIT refuses these with the `DynamicUse` refusal (its own message, the span of the use):

- A dynamic function used as a value, as a component, or as an init, entry or component root. Its closures would be
  JIT closure objects, which the interpreter cannot call. Points 2–4 of the Decision are still not built.
- A call that passes or returns a function, signal or element (`crosses_to_interp`), and a program with a global of
  such a type: a closure of compiled code is not a closure of the interpreter.
- The globals are copied on every interpreter call (all non-source globals). That is linear in the globals per call and
  is the cost of this scheme; a dynamic function in a hot loop pays it.
- `kachel_rt::uniform` is still unused by the JIT (M3-24 decides).
