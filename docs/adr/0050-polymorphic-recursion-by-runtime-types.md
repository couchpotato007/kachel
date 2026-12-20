# 0050: Polymorphic recursion on the JIT by runtime types

Status: accepted (decided by the user: run it like Rust's `dyn` instead of forbidding it); the details below are
proposed (decided by Claude, for review)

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
