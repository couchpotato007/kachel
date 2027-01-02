# 0011: Closures capture by value and cannot assign to captures

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-19)

## Context
SPEC 4 and 7 say that values are immutable, except `var` locals and `state` cells, and that `var` is never shared
between frames. A closure that keeps hidden mutable state between calls would be shared mutable state outside
`state`. Shared mutable state belongs to `state` (M2), where its owner is visible.

## Decision
- A lambda gets a copy of each variable it uses, taken when the lambda is created. The copy is the lambda's
  environment; it is fixed for the lifetime of the closure except through its own parameters.
- Assigning to a captured variable inside a lambda is a compile error, `E0206` ("cannot assign to `count`:
  closures capture by value"). A `var` declared inside the lambda body is assignable as usual.
- A lambda that needs to change a value returns the new value, and the caller keeps it. Counters use `state` in M2.

## Consequences
- A closure has no hidden state: calling it twice with the same arguments gives the same result, and the creating
  frame never sees a change made inside the closure.
- Because captures never change after creation, the compiled code can store them unboxed in the closure object
  (ADR 0004 for the memory model) and does not need a shared cell for them.
- Programs that want a counter must write it out with `state` (M2) or pass the value along.
