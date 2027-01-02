# 0017: The M1 standard library

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-19)

## Context
M1 ticket #13 completes the standard packages of SPEC section 8 (`std/str`, `std/math`, `std/array`, `std/map`,
`std/option`, `std/result`) and the built-ins `sort`, `min` and `max`. The guiding principle (ADR 0001 and the project
notes) keeps the language small: functions are written in Kachel wherever the language can express them, and host
code is used only where the interpreter must do the work.

## Decision
1. **Split.** A function is Kachel source in the package unless it needs host work: string internals, float math,
   map internals, sorting with a function, and slicing with a panic message. Native functions are named in the
   intrinsic table (`kachel-std/src/lib.rs`) and run in `kachel-ir`.
2. **Intrinsic table.** Each intrinsic has a `doc` (never empty, checked by a test) and a `public` flag. A
   non-public intrinsic is a helper of its package and is not exported (`map.fetch`, `str.find_at`,
   `str.parse_int_raw`, `str.parse_float_raw`). An intrinsic cannot name an enum in its signature, so a function that
   returns an `Option` is a Kachel wrapper around a helper that returns `-1` or a `(bool, value)` pair.
3. **Annotations.** Every `pub` function and `pub let` of a standard source is annotated (all parameters, the result
   type, and `where` when a constraint is needed) and has a `---` doc comment directly above it. A Rust test enforces
   this.
4. **Keyword rename.** `option.or(o, other)` is named **`option.or_else`**. `or` is a keyword of the language, so
   `fn or(...)` does not parse. The rename was decided by the coordinator of M1.
5. **No generic `sum`.** `array.sum(xs: [int]): int` and `array.sum_float(xs: [float]): float` are separate. A generic
   `sum` would need the zero of an unknown `num` type for an empty array, which the interpreter cannot produce.
6. **`abs` and `fabs`.** `math.abs(x: int): int` is written in Kachel: the negation of the smallest int panics with
   `E0501` because negation is checked. `math.fabs(x: float): float` is native.
7. **`sort_by` takes a less-than function.** `array.sort_by(xs, less)` takes `less(a, b): bool`, a strict
   less-than, and is a stable merge sort run by the host, which calls the function for each comparison. Equal
   elements keep their order.
8. **Scalar indexes.** Every index and length of a string counts Unicode scalar values, not bytes. `str.len`, `find`,
   `slice` and `chars` agree with each other.
9. **No `map.with_hash` in M1.** Maps use the built-in `hash`; a custom hash waits for a later milestone.
10. **Failures.** `slice` (strings and arrays) panics with `E0503` when a range is out of bounds or `start > end`.
    `unwrap` panics with `E0505`, `unwrap on None` or `unwrap on Err(<shown error>)`. `abs` of the smallest int
    panics with `E0501`. A failing native function is reported at the call site in the caller, and its intrinsic
    frame is left out of the stack.
11. **Edge cases.** `take`, `drop` and `repeat` clamp: `take` and `drop` with a count below zero, and `repeat` with a
    negative count, give the empty array or string. `zip` is as long as the shorter array. `min` and `max` on an
    empty array give `None`; a tie keeps the first element. The built-in `min(a, b)` and `max(a, b)` keep the first
    argument on a tie. `clamp(x, lo, hi)` gives `lo` when `x < lo`, otherwise `hi` when `x > hi`, otherwise `x`.
12. **Strings.** `split` with an empty separator splits into scalars; otherwise it follows Rust. `lines` and `trim`
    follow Rust (`trim` removes Unicode whitespace). `replace` with an empty `from` inserts `to` between scalars and at
    both ends, as Rust does. `repeat` with a negative count gives the empty string. `parse_int` takes an optional sign
    and decimal digits. `parse_float` takes Rust's float syntax, which includes `inf` and `NaN`.
13. **Floats.** `round` rounds halfway cases away from zero. `is_nan` and `is_finite` are the predicates. `nan` and
    `inf` are constants made by a division.
14. **Wrapping arithmetic.** `wrapping_add`, `wrapping_sub` and `wrapping_mul` use two's complement and never panic.
15. **Map entries.** `map.entries` gives the (key, value) pairs in insertion order, as `for` does. `map.update` calls
    `f` with `None` when the key is missing.
16. **Arity.** A wrong number of type arguments for `Map` and `Range` is `E0315`, as for enums and aliases.
17. **Built-ins.** `sort`, `min` and `max` are built-ins with the `ord` constraint (SPEC 6.5), so no import is needed.
    `sort` is stable.

## Consequences
- The standard library is the list in `docs/LANGUAGE.md`. Adding a function means adding its Kachel source or its
  intrinsic row with a doc, and a golden test.
- Intrinsics that call Kachel functions (`sort_by`) run the call with the interpreter's own stack, so a panic inside
  the function shows the native frame's call site.
- The coordinator decided the `or` rename; the other decisions above are proposals for review.

## Amendment (2026-12-19, decided by the user)
`option.or_else` takes a function, as in Rust: `or_else(o: Option[a], f: fn() -> Option[a]): Option[a]`, calling `f`
only for `None`. There is no variant that takes a value (write `fn() x end`); `unwrap_or` keeps its value argument. An
agent that knows Rust otherwise gets a type error from the most natural call. Ticket under #34.
