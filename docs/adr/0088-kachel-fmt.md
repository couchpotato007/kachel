# 0088: `kachel fmt` keeps the line breaks

Date: 2026-12-23 · Status: accepted (decided by the user in the M9 grilling session). For M9. The points under "Details" are
accepted too (proposed by Claude, accepted by the user 2026-12-24).

## Decision
1. `kachel fmt` unifies indentation (2 spaces), spacing and blank lines, and **keeps the author's line breaks**, as `gofmt` does.
2. There are no settings.
3. The LSP offers the same formatter, so that an editor can format on save.

Not chosen: breaking lines anew at a fixed width, as `rustfmt` does. It is much more work, and it would tear apart properties that
are grouped on purpose; the examples have 118 lines over 100 characters.

## Details (proposed by Claude, accepted by the user 2026-12-24)
- A file with a syntax error is left unchanged, with its diagnostics.
- `--check` changes nothing and names the files that are not formatted.
- Formatting twice gives the same text as formatting once, and never changes the tokens or comments of a program.
- `--check` has exit code 3 when a file is not formatted, 1 for an error (a syntax error, a missing file), 0 otherwise. A directory
  is formatted with its subdirectories, without the hidden ones.

## Rules (proposed by Claude, accepted by the user 2026-12-24; built in #212, `crates/kachel-syntax/src/format.rs`)
The formatter replaces only the white space between two tokens. It needs no tree beyond the check that there is no syntax error.
1. **Line breaks** stay where the author wrote them. No line is joined or broken.
2. **Indentation.** A line is 2 spaces deeper than the line on which its innermost open block or bracket starts; a line that starts
   with `end`, `else`, `elseif`, `)`, `]` or `}` is at the level of that line. It is 2 spaces deeper again when it continues an
   expression: the line before ends with an operator, `=` or `=>`, or this one starts with an operator. The plugin's `indent.lua`
   has the same rule; a test reindents the formatted examples with it.
3. **Spaces.** One space between two tokens, except: none inside `( )` and `[ ]`, before `,` `:` `)` `]`, round `.`, after the `-` of a
   negative value, and before the `(` of a call or the `[` of an index.
4. **Braces.** None inside those of a record, a record pattern and a record type (`{a = 1}`), one inside those of an element and of its
   modifier blocks (`Row { hover = { gap = 1px } }`). Empty ones are `{}`.
5. **Blank lines.** At most one, none at the start and the end of a file or a block. An item of several lines has one before and after
   it; the comments directly above it belong to it. Items of one line (`import`, `let`) stay grouped as written.
6. **Comments and strings** stay as written, the code in an interpolation too. White space at the end of a line goes. The spaces before a
   comment at the end of a line stay, because the comments of several lines can be aligned.
7. The file ends with one line break, and `\r\n` becomes `\n`.

The tests format every valid program of the examples, the golden cases, the benchmarks and the standard packages: the tokens stay, a second
time changes nothing, and other white space between the same tokens gives the same text. The four example shells needed four changed
lines, so the rules are the style that the code had.

## Consequences
- Two authors can still break the same code differently.
