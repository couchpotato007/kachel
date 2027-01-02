# 0004: Reference counting with in-place reuse, no cycle collector

Date: 2026-12-19 · Status: accepted (decided by the user)

## Context
Options were tracing GC (pauses, more idle memory), arenas and allocators as in Odin (lifetimes are the programmer's
problem, bad for agents and long-lived widget trees), ownership and borrowing as in Rust (much language complexity),
and reference counting. Even counted heap values are much faster than a dynamic language where everything is boxed.

## Decision
1. Non-atomic reference counting. Compiled code gets increments and decrements inserted by the compiler, with borrowed
   parameters and in-place reuse when the count is 1 (Perceus, as in Koka and Lean).
2. No cycle collector: immutable values cannot form cycles; shared mutable cells exist only as `state`, owned by a
   component scope and released with it.
3. Program code is single-threaded; worker threads belong to the runtime.

## Consequences
- Deterministic release, no pauses, low idle memory.
- Closures that capture `state` must not outlive their scope; the runtime detaches subscriptions when it dies.
