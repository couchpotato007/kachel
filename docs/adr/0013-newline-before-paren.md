# 0013: A parenthesis that starts a line begins a new statement

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-19)

## Context
SPEC 4 makes `f(x)` a call through the postfix rule `postfix = primary ( "(" args ")" | ... )*`. Without a line
rule, a line that starts with `(` continues the expression of the line before it. This breaks tuple patterns and
tuple statements: `let (a, b) = p` followed by a line `(a, b)` parses as the call `p(a, b)`. Match arms make it
worse, since an arm can start with a tuple pattern: `(x, y) => ...` after an arm body that ends in a name.

## Decision
1. A `(` that is the first token on its line never continues the previous expression as a call. It starts a new
   statement, or a new arm of a `match`.
2. The lexer records on every token whether a newline comes before it (`Token::newline_before`); the parser checks
   the flag in the postfix rule. Comments count as text in the gap, so a line comment does not hide the newline.
3. The rule covers `(` and `[` (indexing, added with M1-10).
4. Parentheses that start a line still group or call when they are written on the same line as the callee. `f(` on
   one line keeps working.

## Consequences
- Tuple statements and tuple patterns can start a line. `let (a, b) = p` followed by `(b, a)` is two statements.
- A call whose argument list is written on the next line is no longer a call: `f` newline `(x)` is two statements.
  Nobody writes that style in the examples of SPEC 4; a formatter would keep the parenthesis on the callee line.
- Negative literal patterns are not supported, for a related reason: a line starting with `-` continues the previous
  expression as subtraction. A line rule for `-` is not decided here.

## Amendment (2026-12-19, decided by the user)
A `-` that is the first token on its line never continues the previous expression as a subtraction either; it starts a
new statement or a new `match` arm. Negative integer literal patterns (`-1 => ...`) become possible. A multi-line
subtraction breaks after the operator (`a -` newline `b`). `-` is the only binary operator that is also a prefix, so
the rule covers no other operator. Ticket under #34.

## Amendment (2026-12-24, proposed, decided by Claude, for review)
The name after a `.` is on the same line as the `.`. A `.` that starts a line still continues the expression of the line before. An unfinished
`math.` then does not take the first word of the next line as its name (ADR 0087). The same holds for the type after the `:` of a parameter,
a result, a `let` or a `var`; the type can go on on the next lines (`: {` newline).
