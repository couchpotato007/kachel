# 0014: Enums, the prelude and match

Date: 2026-12-19 · Status: proposed (decided by Claude, for review)

## Context
M1-07 adds enums, the built-in `Option` and `Result` types, and `match` with exhaustiveness checking (SPEC 8).
Several choices were open: how enum payloads are named, where the built-in types live, how variants are resolved,
and how far the exhaustiveness check goes.

## Decision
1. An enum is `enum Name[params] Variant(T, ...) Other(field: T, ...) Bare end`. Payload fields are positional; a
   field name is documentation only. Enums are nominal and may be recursive. Type parameters are lower-case names.
2. A variant without a payload is a value. A variant with a payload is a function that builds the value, so it can
   be passed on (`let make = Circle`).
3. The built-in `Option[a]` (`Some`, `None`) and `Result[a, e]` (`Ok`, `Err`) are declared in Kachel in the prelude,
   `kachel-std/std/prelude/prelude.kl`. The prelude is loaded as a package and is visible in every package without
   an import; no package can import it. A variant of the own package shadows a prelude variant of the same name.
4. Variant names resolve in this order: the own package's enums (then a bare name is ambiguous if two enums of the
   package share it, `E0213`), then the prelude. `Enum.Variant` names a variant of that enum; `pkg.Variant` names an
   exported variant of an imported package.
5. Types in annotations: `Name[args]` and `pkg.Name[args]`. Argument counts must match (`E0315`). An unknown type
   name is `E0215`.
6. `match` tries its arms in order. An arm is a pattern, an optional guard and one expression. Guards see the names
   the pattern binds. The arms unify to one type.
7. Exhaustiveness uses the usefulness algorithm (Maranget). A missing value is reported with a concrete example
   (`Rect(_, _)`, `Some(Rect(_, _))`); when several are missing, up to three are listed. Guarded arms do not count
   towards coverage. Booleans are a complete two-constructor type; int, string and float literals never complete a
   type, so such a match needs `_` or a name.
8. An arm that no value can reach is warning `W0001`. Warnings do not change the exit code of `kachel check`
   (exit 0) and `kachel run` does not print them.
9. A `let` pattern must be irrefutable: a name, `_`, a tuple or a record whose parts are irrefutable. A refutable
   `let` is `E0402`.
10. A float literal is not a pattern (`E0404`). Negative integer literal patterns are not supported yet: a line
    that starts with `-` continues the expression above, as ADR 0013 describes for `(`.

## Consequences
- The prelude costs one more package in every run; it is parsed and checked each time.
- `==` on enum values is not available yet (`E0301`), like tuples and records until constraints arrive (M1-09).
- A top-level `let` that destructures is still rejected by the parser (`E0101`), as before this ticket.
- Imported-package ambiguity (two enums of an imported package with the same variant name) is reported as `E0213`
  without fixes, because `pkg.Enum.Variant` is not in the grammar.
