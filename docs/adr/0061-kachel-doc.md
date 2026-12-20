# 0061: `kachel doc`, the package reference from the CLI

Date: 2026-12-20 · Status: proposed (decided by Claude, for review). The idea came from the user in the M4 session
(ticket #101, M4-02b).

## Context
`docs/LANGUAGE.md` was the only reference for agents. It held both the language and every package's API, so it grew
past its line budget (1048 lines after M4-02), and `kachel/style` (M4-04 to M4-06) adds many utilities. An agent needs
the API of one package at a time. `kachel query symbols` already reads the `---` doc comments of the embedded packages.

## Decision
1. **`kachel doc`** lists the embedded packages with a one-line summary. `kachel doc PKG` prints the package doc and,
   for each `pub` item in source order, its signature and doc comment. `kachel doc PKG.NAME` prints one item. `--json`
   gives the same data: the `query symbols` objects plus the package doc. An unknown package or item is `E0027`.
2. **Package doc.** It is the first `---` block of the package's main file that is followed by a blank line and not
   by an item. It is written for users. The `--` maintainer header (SPEC references, native functions) stays beside
   it.
3. **Doc comments are the reference.** Every `pub` item of an embedded package has one (a test checks it). Examples in
   them (`kachel run` plus `output`, as in LANGUAGE.md) run on both backends (`tests/doc_examples.rs`). Examples that
   need a `--fake` file stay in LANGUAGE.md.
4. **LANGUAGE.md** explains the language and the concepts, and points to `kachel doc PKG` for each package. Its budget
   is 1100 lines, checked by `tests/language_md.rs`; this supersedes the 1200 of the ADR 0059 amendment. Moving the
   package lists out saved only about 40 lines (996 after #101), and the M4 style, flex, modifier and pointer sections
   need room, so 1000 would only be reached by cutting checked examples of language rules.
5. `kachel/style` documents its utilities, modifiers and palette as doc comments, so that `kachel doc kachel/style` is
   their reference.

## Consequences
- The facts of the per-package bullet lists moved into the doc comments. LANGUAGE.md keeps rules, codes and behaviour.
- `kachel-cli` depends on `kachel-std` directly.
- Shared helpers for running checked blocks are in `crates/kachel-cli/tests/common/`.
