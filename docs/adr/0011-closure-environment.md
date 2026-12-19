# 0011: Closures capture by value and keep their captures between calls

Date: 2026-12-19 · Status: proposed (decided by Claude, for review)

## Context
SPEC 7 and the M1 ticket (#5) say that closures capture by value: a captured `var` keeps the value it had at
capture time, and later assignments in either place do not affect the other. The ticket does not say whether an
assignment made by the closure itself survives into its next call.

## Decision
- A lambda value copies the values of its free variables when it is created. The closure's environment is kept in
  the closure and is not shared with the creating frame.
- Each call starts from a copy of the environment, and the copy is written back when the call returns (also on a
  panic or a `return`). So a counter closure `fn() count += 1; count end` counts up across calls, while the
  `count` of the creating function does not change.
- A lambda's frame is its own: parameters first, then captured slots, then the other locals.

## Consequences
- Counters and small pieces of state work without any new language feature.
- The copy-in and copy-out cost is proportional to the number of captured variables, per call.
- The compiled code (later milestone) must keep the same rule. It will hold the environment in the closure object,
  so the interpreter and the compiled code agree on the results.
