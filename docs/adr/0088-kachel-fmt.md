# 0088: `kachel fmt` keeps the line breaks

Date: 2026-12-23 · Status: accepted (decided by the user in the M9 grilling session). For M9. The points under "Details" are
proposed (decided by Claude, for review).

## Decision
1. `kachel fmt` unifies indentation (2 spaces), spacing and blank lines, and **keeps the author's line breaks**, as `gofmt` does.
2. There are no settings.
3. The LSP offers the same formatter, so that an editor can format on save.

Not chosen: breaking lines anew at a fixed width, as `rustfmt` does. It is much more work, and it would tear apart properties that
are grouped on purpose; the examples have 118 lines over 100 characters.

## Details (proposed)
- A file with a syntax error is left unchanged, with its diagnostics.
- `--check` changes nothing and names the files that are not formatted.
- Formatting twice gives the same text as formatting once, and never changes the tokens or comments of a program.

## Consequences
- Two authors can still break the same code differently.
