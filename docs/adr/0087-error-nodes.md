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
