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
   need room, so 1000 would only be reached by cutting checked examples of language rules. (superseded by the amendment
   below)
5. `kachel/style` documents its utilities, modifiers and palette as doc comments, so that `kachel doc kachel/style` is
   their reference.

## Consequences
- The facts of the per-package bullet lists moved into the doc comments. LANGUAGE.md keeps rules, codes and behaviour.
- `kachel-cli` depends on `kachel-std` directly.
- Shared helpers for running checked blocks are in `crates/kachel-cli/tests/common/`.

## Amendment (2026-12-21): feature guides

Status: proposed (decided by Claude, for review). It builds on the decision of the user in the M5 grilling (ticket #106):
the concepts that span packages (styles, services, shell surfaces, the inspector, the developer tools) are guides, and
LANGUAGE.md keeps the language.

1. **Guides are Markdown documents** in `docs/guides/NAME.md`, embedded in the binary (`crates/kachel-cli/src/guides.rs`).
   Each starts with a `# Title` line; its first paragraph is its summary, and the first sentence of it is the one-line
   summary of `kachel doc guides`. The six guides are `styles`, `motion` (a stub until M5-01), `surfaces`, `services`,
   `inspector` and `tools`.
2. **`kachel doc guides [--json]`** lists the guides; **`kachel doc guide NAME [--json]`** prints one: its Markdown
   exactly as embedded, or `{"name", "summary", "text"}`. An unknown name is `E0031`, and its note lists the names.
3. **Guide blocks are checked like LANGUAGE.md blocks.** `common::check_blocks` runs the `kachel` blocks of a document on
   both backends, `fake=NAME` blocks included (ADR 0061, point 3 extended). Every guide file must be embedded: a test
   compares the files of `docs/guides/` with the guides `kachel doc guides` lists.
4. **The LANGUAGE.md budget is 800 lines** (supersedes the 1100 of point 4). It keeps the language up to "Option, Result,
   pipes, panics and tests", the standard library, the basics of components, elements, state and bindings, "Calls, the
   stack limit and limits", and a "Finding things" section that names the guides. The feature sections move verbatim
   into the guides, their code blocks still checked.
5. **Doc comments stay the reference of each package.** Guides explain concepts across packages; they do not repeat the
   signatures that `kachel doc PKG` prints.

## Consequences (amendment)
- An agent loads LANGUAGE.md for the language and reads a feature guide with one command.
- The guide summaries are goldens (`tests/golden/doc/guides`), so a change of a guide's first sentence is a visible diff.

## Amendment (2027-01-01): the language reference is a guide

Status: proposed (decided by Claude, for review). In #332 an agent that had only `kachel doc` could not find the rules of the
language: LANGUAGE.md was not in the binary.

1. `docs/LANGUAGE.md` is the first guide, `language`. The HTML comment at its top is for the block harness and is not printed.
   Its blocks are checked once, as LANGUAGE.md.
2. `kachel doc` without arguments ends with a line that names `kachel doc guides` and `kachel doc guide NAME`. The JSON form is
   unchanged.
