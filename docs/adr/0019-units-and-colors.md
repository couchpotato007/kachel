# 0019: Units and colors

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-19)

## Context
M2 ticket #18 adds the literals and types of SPEC 10.3: `Length` (`8px`), `Duration` (`200ms`, `2s`) and `Color`
(`#rrggbb[aa]`). Two details were open: how `float(x)` accepts more than `int`, and how exact `Duration` literals are.

## Decision
1. **Built-in nominal types.** `Length`, `Duration` and `Color` are types of their own, written in annotations under
   those names. A qualified name (`m.Color`) is still a package's type. Their values are `f64` pixels, `i64`
   milliseconds and RGBA bytes.
2. **Literals in the lexer.** A number followed directly by `px`, `ms` or `s` is one token. Any other letters after a
   number are E0109. A `Duration` literal is computed in exact decimal arithmetic (no float rounding): it must be a
   whole number of milliseconds and fit an `i64`, else E0110. A `#` with six or eight hex digits is a color token,
   else E0111.
3. **Arithmetic.** `Length` computes like `float`, `Duration` like `int` (`/` truncates, overflow panics with E0501).
   `Length` and `Duration` are `num`; `eq` holds for all three; `ord` for `Length` and `Duration`; `hash` for
   `Duration` and `Color`. A unit never mixes with another type: the mismatch is the ordinary E0301.
4. **Conversions.** `px(f: float): Length` and `ms(i: int): Duration` are built-ins. `float` takes an argument of
   the internal constraint `conv` (printed as "int, Length or Duration"), which only the checker can ask for: no
   `where` clause can name it. A generic function whose `float` argument is still open carries `conv`, so
   `kachel annotate` leaves that function alone instead of writing a `where` clause that cannot be written. The user
   must then write the parameter type.
5. **Show.** A `Length` prints like a float without the `.0` (`8px`). A `Duration` prints in `s` when it is a whole
   number of seconds (and not zero), else in `ms`. A `Color` prints lowercase `#rrggbb`, and `#rrggbbaa` when the alpha is not `ff`.

## Consequences
- Codes: E0109 unknown unit suffix, E0110 duration not whole or out of range, E0111 malformed color.
- An unqualified `Color`, `Length` or `Duration` in an annotation is always the built-in type, so a user's own type of
  one of these names can only be used with a package prefix (`m.Color`).
- Open: a generic `float` helper cannot be annotated in source yet. The fix is a later decision (for example a public
  constraint alias), not part of M2 ticket #18.
- Vectors (ADR 0084) do not change this rule: a vector and a `float` mix as ADR 0084 says, and a unit never mixes with a
  vector, so `width * 2` and `vector * width` stay the ordinary E0301.
