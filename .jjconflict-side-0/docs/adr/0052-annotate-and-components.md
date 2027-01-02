# 0052: `kachel annotate` and components (#82)

Date: 2026-12-20 · Status: accepted (proposed by Claude, accepted by the user 2026-12-20)

## Context
`kachel annotate` (SPEC 11.1) inserts the inferred signature of every function that lacks a parameter or return
annotation. A component (SPEC 10.1) has one parameter, `<props>`, and its return type is `Element` by definition. Its
header has no return type and no `where` clause in the grammar. Before this decision `annotate` treated the props as
an unannotated parameter and wrote `: {}` after the `)`, so `component Hello(): {}` did not parse (E0101).

The grammar allows a props type after the `}` of the props: `component Pair({left, right = "r"}: {left: string,
right: string})` (LANGUAGE.md, Components).

## Decision
- A component header never gets a return type.
- A component with props and without a props type gets its inferred props type, written between the `}` and the `)`.
  A component without props gets nothing (`component Name()` has no props type to write).
- A component whose props type needs a `where` clause (a constraint on a type variable) is left as it is, because the
  grammar cannot express that clause for a component.
- `annotate` writes only signatures. The body of a component (its locals and lambdas) is never changed.

## Consequences
- `crates/kachel-cli/tests/annotate_roundtrip.rs` has component source cases: `check` is clean after `annotate`, a
  second `annotate` writes nothing, and no component header gets a return type.
- The props type written for a component with defaults (`{v = None}`) can be generic, such as `Option[a]`. The
  component is then generic like an annotated function.
