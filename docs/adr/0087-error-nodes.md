# 0087: A syntax error becomes an error node, and the rest is checked

Date: 2026-12-23 · Status: accepted (decided by the user in the M9 grilling session). For M9.

## Context
After a syntax error the parser skips the rest of the top-level item, and a package with a syntax error is not type-checked. While
someone types, the code is broken most of the time: after `math.` there is nothing to complete from.

## Decision
1. The parser puts an **error node** where it cannot go on and continues inside the item.
2. The checker gives an error node an open type and reports nothing that follows only from it. Everything else is checked as usual.
3. This holds for every command, not only for the LSP: `kachel check` reports syntax errors and type errors in one run.
4. A program with a syntax error still does not run.

Not chosen: answering from the last version without errors. It is cheaper, but does not know the names just written.

## Consequences
- Parser and checker change at their core, and some golden cases show more diagnostics.
- An agent needs fewer rounds to repair a file. A wrong follow-up error would cost it one, so point 2 needs tests of its own.

## Built (#205) (proposed, decided by Claude, for review)
- **What an error node is.** `ExprKind::Error(parts)` in the place of an expression, with the parts that were read; `Pattern::Error` in the
  place of a pattern. An unfinished head of an item (`fn f(`) still loses the item; #206 changes that.
- **Its type** is `Ty::Error`, not a fresh type variable: it is equal to every type and stays unknown. A variable would take the type of
  its first use and make the second one an error.
- **Where the parser goes on.** At the next statement, entry, argument or arm, and never past the brackets, the `end` or the item that is
  open. The start of an item (`fn`, `component`, ... at the column of the current item) always ends the broken one. An unfinished
  expression does not take the next line as its operand if that line starts with a keyword or belongs to a block.
- **Doubt.** An expression at whose end something else was expected (`f(a b`, `[x y`, `gap 4px`) can be unfinished itself. It becomes a part
  of an error node, and so does its last operand: what they contain is checked, but not their types.
- **Skipped names.** The parser keeps the names of the text that it skips. Such a name can be declared there, so E0201, E0210, E0215 and
  E0217 are not reported for it, in this package and in those that import it. If the name of a declaration is missing, no unknown
  name is reported in its scope.
- **The name after a `.`** must be on the same line. Without this rule `math.` takes the first word of the next line as its name, and the
  error is reported there. A `.` at the start of a line still continues the expression.
- **Order.** Syntax errors come first, then the other diagnostics. `run`, `test`, `render`, `dump`, `bench` and `annotate` refuse a program with
  any error, as before.
- **How it was tested.** Two fuzz tests, one for the parser and one for the checker, cut example programs off after a token and delete single
  tokens, at evenly spread places; nothing may panic. With `KACHEL_BROKEN=1` the checker's test prints every diagnostic that is not a syntax error, to be read.
- **Known follow-up errors.** A deleted token can leave a program that is valid up to another place, and then the report is about the program as
  written: a missing `(` in `f x)`, a missing `.` in `1.0`, a missing `]` or `}` before the next child, a missing `--`. Text that is cut off
  at the end, which is what typing produces, gives few of them.
