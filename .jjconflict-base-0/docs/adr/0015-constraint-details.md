# 0015: Constraint details

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-19)

## Context
M1-09 adds the constraints `eq`, `ord` and `hash` next to `num` (SPEC 6.5), their structural rules, the `where`
clause in messages, defaulting and the runtime semantics. SPEC 6.5 fixes the rules; these choices were open.

## Decision
1. The constraint set is `num`, `eq`, `ord`, `hash`, and `show`. `show` is satisfied by every type, so it is never
   recorded on a variable and never printed; `print`, `show` and interpolation take any type.
2. Structural rules: `eq` holds for every type except functions. `ord` holds for `int float bool string`, for tuples
   and enums whose parts are `ord`, and never for records or `()`. `hash` is `eq` without `float`. `num` holds for
   `int` and `float`.
3. A constrained variable bound to a compound type passes the constraint on: tuple elements, record fields, the row
   variable of a record (rows carry constraint sets too), and for an enum its type arguments and the payloads of its
   variants with the arguments substituted. A recursive enum is checked co-inductively: an enum type reached again
   with the same constraint is assumed to hold. A depth limit stops enums that grow with each level. Arrays and
   `Map` (M1-10, M1-11) only need one more case in the structural check.
4. Each variable records a constraint once per kind.
5. Errors: comparing functions (directly, nested, or through a variable) is E0316 "functions cannot be compared",
   labelled at the operator and at where the function type came from. Every other unsatisfied constraint is E0310,
   for example `{x: int} does not support <` and `float does not support hash`.
6. Printing: a `where` clause follows the type. Variables are named in order of appearance; for each variable its
   constraints come in the order `num, eq, ord, hash`, with no simplification between them, for example
   `fn(a, a) -> a where ord a` and `fn(a, b) -> bool where num a, ord a, eq b`.
7. Defaulting: an unresolved `num` variable in the body of `pub fn main()` becomes `int`. Any other unresolved
   constrained variable there is E0317 "cannot infer the type here", with a note `add an annotation`. A variable
   that a `let` generalised is not ambiguous. E0317 is reported only when the package has no other error, because a
   failed unification leaves its variables unbound and would otherwise cause a second, misleading error.
8. Runtime: `==` and `!=` use structural equality with IEEE semantics for floats (`NaN != NaN`, `0.0 == -0.0`).
   `<`, `<=`, `>`, `>=` use one total order: ints numerically, floats by `float_order`, `false < true`, strings
   by Unicode scalar values, tuples lexicographically, and enum variants by declaration order and then by payload.
   `float_order` refines the IEEE total order of SPEC 6.5 for NaN: every NaN equals every other NaN and is greater
   than every other float, `+inf` included, whatever its sign bit; other floats use `f64::total_cmp`, so `-0.0 < 0.0`.
   This is the order of Java's `Double.compare`.
9. `show` format: an int in decimal, a float as `print` shows it (`1.0`, `1e-7`, `inf`, `NaN`), a bool, `()`, a
   string raw at the top level and quoted inside a compound value (escapes `\n \t \\ \"`), tuples `(1, "a")`,
   records `{x = 1.0, y = 2.0}` with fields in label order, variants `Some(1)` and `None`, functions `<fn>`.

## Consequences
- `-0.0 < 0.0` is true while `-0.0 == 0.0` is true. The order is SPEC 6.5's total order (signed zeros apart);
  `==` keeps IEEE equality. The two disagree on signed zero and only there.
- NaN is the one place where `float_order` departs from the IEEE total order of SPEC 6.5: the IEEE order puts a
  NaN below `-inf` when its sign bit is set, and `0.0 / 0.0` has that sign on x86. Making the order independent of
  the sign bit keeps `(0.0 / 0.0) < 1.0` false on every platform.
- `hash` has no caller until `Map` (M1-11). The variant is marked as not constructed until then.
- A top-level `let` that stays monomorphic (not a value) and has an unresolved constrained variable is not reported;
  E0317 covers `main` only, as SPEC 6.5 says.
- Comparisons of values whose type is still open are checked when the type becomes known, so an error can point to
  a use far from the comparison; the labels show where the type came from.
