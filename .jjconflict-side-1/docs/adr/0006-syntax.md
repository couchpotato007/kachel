# 0006: Lua look, expression-oriented, minimal syntax

Date: 2026-12-19 · Status: accepted (decided by the user)

## Context
The language should look like Lua but stay minimal and fit HM inference. Lua's `x:f()` method syntax would need the
compiler to pick `f` by the type of `x`, which does not fit HM and contradicts qualified-only access.

## Decision
1. Blocks with `then` / `do` ... `end`; everything is an expression; no statement separators; `fn`, `let`, `var`
   instead of `function` and `local` (`local` marks file-private items, ADR 0007).
2. Pipes `x |> f(a)` mean `f(x, a)`; the standard library and services take the subject first.
3. One lambda form, `fn(x) ... end`; no short form.
4. Removed from the first draft: `defer` (reference counting leaves nothing to clean up by hand), `byte` and `b'a'`,
   1-tuples, fixed-size SIMD vectors, block comments.

## Consequences
- One way to write each thing, which agents get right more often.
- Lambdas in pipes are somewhat verbose.
