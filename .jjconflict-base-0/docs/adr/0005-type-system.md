# 0005: HM with structural records, a closed set of constraints and optional annotations

Date: 2026-12-19 · Status: accepted (decided by the user)

## Context
The language must stay minimal. Odin's approach: the language brings what everyone needs built in, so users never need
to define their own abstractions. Haskell-style type classes would cover arithmetic, equality and printing, but bring
instances, coherence and harder error messages.

## Decision
1. Hindley-Milner with let-polymorphism, level-based generalization and the value restriction.
2. Records are structural with row polymorphism (Rémy-style, no duplicate labels), matching the Lua table look.
   Monomorphization closes every row, so field access is a fixed offset.
3. Enums are nominal; their payload types are always written; `match` is exhaustive.
4. No type classes, traits or overloading. A closed set of constraints `num eq ord hash show serde`, derived
   structurally and resolved during monomorphization. Custom behavior is passed as functions.
5. **Annotations are optional** everywhere a name is introduced and checked when present; they help agents and
   localize errors. The annotation syntax can express every inferred type (row variables, `where` constraints).
   Structural type aliases name types. A missing annotation is never a warning; `kachel annotate` inserts inferred
   signatures.
6. Literals are monomorphic; no implicit conversions; no `nil`. No effect system (ADR 0009).

## Consequences
- Predictable inference and readable errors, which matter most for agents. Without annotations an error can surface
  far from its cause, so type errors must show where each type came from.
- No user-defined `+` on vectors and no custom equality.
- Monomorphization grows code size; acceptable for a shell.
