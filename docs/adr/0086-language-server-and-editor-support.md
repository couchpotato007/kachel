# 0086: `kachel lsp`, a tree-sitter grammar and a Neovim plugin; no `kachel serve`

Date: 2026-12-23 · Status: accepted (decided by the user in the M9 grilling session). For M9. The points under "Details" are
accepted too (proposed by Claude, accepted by the user 2026-12-24). Amends ADR 0010 (point 4).

## Context
ADR 0010 and SPEC 11.5 planned `kachel serve`, a JSON-RPC protocol of our own, with an LSP adapter over it. Since then agents got
`--json` on every command and `kachel mcp`, so the protocol of our own has no user left. The user works in Neovim (configured with nvf)
and wants a plugin and a tree-sitter grammar.

## Decision
1. **`kachel lsp` calls the checker directly.** `kachel serve` is dropped.
2. **Features:** diagnostics while typing, quick fixes, hover, definition, references, symbols, completion, signature help, inlay hints,
   rename, formatting (ADR 0088) and document colors. No semantic tokens: the highlighting comes from tree-sitter.
3. **Inlay hints** show the inferred types of the parameters and the result of named functions without annotations, nothing else.
4. **Rename** covers every name with one definition, and the props of components. A record field is refused with a message: a function
   on `{x: float | r}` takes any record with `x`, so its uses cannot be found with certainty.
5. **Project root:** the nearest directory upwards with a `main.kl`, else the directory of the file. There is no project file. The plugin
   can override the root. One server serves several roots.
6. **Agents get the same functions** as `kachel query complete` and `kachel query rename`, with `--json` (ADR 0010).
7. **The grammar serves the editor only** (highlights, indents, folds, text objects). The compiler keeps its parser. A test makes the
   grammar parse every valid `.kl` file of the examples and golden cases, so that the two do not drift apart.
8. **Grammar and plugin live in this repo**, under `editors/`, so that a change of the syntax changes both in one commit.
9. **The plugin** needs Neovim 0.11 or later and no `nvim-lspconfig`. It adds `:Kachel explain`, `annotate` and `run`, sets no
   keymaps, and takes `kachel` from `PATH` unless told otherwise. The flake packages it with the compiled grammar as `kachel-nvim`; in nvf
   it is one entry of `vim.extraPlugins`. There is no nvf module.

## Details (proposed by Claude, accepted by the user 2026-12-24)
- Every change checks the whole project again after a short delay. `kachel check` takes 95 to 154 ms for the examples in a debug build
  (2026-12-23), so incremental analysis waits until a measurement asks for it.
- The checker reads unsaved buffers through an overlay over the files on disk.
- Rename is refused when the project has errors or the new name clashes.
- `:Kachel run` opens a terminal in a split.
- The generated parser of the grammar is checked in. Neovim and the tree-sitter CLI are in the devshell.

## Consequences
- One protocol less to keep. A tool that wanted `serve` uses the CLI or the LSP.
- The syntax is described twice; the test of point 7 finds what the grammar refuses, not what it accepts by mistake.

## Built (#201)
- The scanner (`editors/tree-sitter-kachel/src/scanner.c`) gives the line rule of ADR 0013: a `(`, `[` or `-` that
  starts a line begins a statement or an arm. `--` and `-=` are never a `-`.
- The keywords are reserved words of the grammar, so `math.` before `end` leaves the `end` to its block.
- `a.B` is a `qualified` node: a variant, or an element when a `{` follows. `let y = a.b` followed by `{x = 1}` is a
  record.
- The value of a declaration may be missing (`let x`), so that typing one does not swallow the item below.
- The highlight queries live in the plugin: `editors/nvim/queries/kachel/highlights.scm`.
- The tests are `crates/kachel-cli/tests/grammar.rs`: every valid file, the corpus, the generated parser, the
  highlights, the keywords.

## Built (#202)
- The plugin is `editors/nvim`: `ftdetect` (`*.kl`), `ftplugin` (settings, the tree-sitter start and the folds), `lua/kachel/indent.lua`
  (the `indentexpr` from the leaves of the tree, so unfinished code works), `lua/kachel/init.lua` (`select` for the text objects)
  and the queries `folds.scm` and `textobjects.scm`. It sets no keymaps and needs no `kachel` binary.
- `packages.kachel-nvim` in the flake: the grammar's `parser` is copied to `parser/kachel.so`; Neovim compiles nothing.
- The test `crates/kachel-cli/tests/neovim.rs` runs a headless Neovim: file type, highlighting, indentation, folds, text
  objects and the missing parser. The examples are indented by the rules as they are.
- The guide is `docs/guides/editor.md` (`kachel doc guide editor`).

## Built (#203)
- `kachel lsp` (`crates/kachel-cli/src/lsp/`) is written by hand on `serde_json`, one thread for stdin, one per root that
  sleeps on its inotify watch, and the main loop with all state. The base protocol and the positions are in `wire.rs` and
  `position.rs`; `uri.rs` maps `file://` URIs; `project.rs` holds the roots, the analysis and the kept diagnostics.
- The checker reads the unsaved texts through `kachel_sema::Overlay` (`crates/kachel-sema/src/load.rs`); a file that is
  only in the overlay is a file of its directory, and a directory that is only in the overlay is a package.
- What differs from "Details" above, or what "Details" left open:
  - A file that is in no root and has no `main.kl` above it is a project of its own, checked as `kachel check FILE` does.
    It has no watch: a change on disk of such a file is seen when it is next checked, not by itself.
  - The roots come from `initializationOptions.roots`; the longest one that contains the file wins. Without a root, the
    nearest directory upwards with a `main.kl` (on disk or unsaved) is the root.
  - Two projects can hold the same file, one below the other. An open document shows the diagnostics of its own project only, a
    file that is not open those of every project. The projects are those of the open documents at any time.
  - The server watches the files itself (inotify, as `kachel run` does); no client file watch is needed.
  - Positions are UTF-16 units, as LSP asks; our columns count characters. A position past its line is the line's end.
  - Full text sync. A client that sends a burst of changes gets the diagnostics of the last text only; a file that never
    had diagnostics gets no `publishDiagnostics` for a clean check (LSP allows it, and `publishDiagnostics` is sent for
    the files with diagnostics and for the files that had some).
  - `KACHEL_LSP_DELAY_MS` replaces the 100 ms delay. It exists for the measurement below, not for users.
- Measurement (`scripts/lsp-delay.py KACHEL examples/bar 30`, debug build, 2026-12-23): with the 100 ms delay the median
  from a change to its diagnostics is 194 ms (maximum 438 ms); with 0 ms it is 89 ms (maximum 315 ms). So the check of
  `examples/bar` takes about 90 ms here and the delay adds 100 ms on top, which is what it is for: a burst of keystrokes
  checks once. The release build: median 140 ms (maximum 271 ms), and 30 ms (maximum 114 ms) without the delay.
- The plugin (`editors/nvim/lua/kachel/lsp.lua`) starts one client for all Kachel buffers with `kachel lsp`;
  `setup({ cmd = ..., roots = {...} })` names the binary (a path or a list) or turns the server off (`cmd = false`).
  A missing binary gives one message that names the path it looked for; a server that exits with a code other than 0 gives
  one message with the code.
- Tests: `crates/kachel-cli/tests/lsp.rs` (the protocol, unsaved text, packages, roots, UTF-16, quick fixes, changes on
  disk, bursts, a file on its own), the unit tests of `lsp/` and of `load.rs`, and three headless Neovim tests in
  `neovim.rs`.

## Built (#204)
- Hover, definition, references, document symbols and workspace symbols (`crates/kachel-cli/src/lsp/requests.rs`, the
  queries of `crates/kachel-sema/src/query.rs`). A request answers from the analysis that its project kept at the last
  check; a changed project is checked first. `refs` and the references of the server find components and types too
  (the index knows the uses of a component and the type names of the annotations). A prop of a component element counts as
  a use of the prop in the component's head.
- The choice for the embedded packages: a definition or a reference that lands in `std/...` or `kachel/...` opens a real,
  read-only file at `$XDG_CACHE_HOME/kachel/std/VERSION-HASH/std/str/str.kl` (else `$HOME/.cache/...`). `VERSION` is the
  version of the binary and `HASH` a hash of all embedded package paths, file names and texts, so a file of another
  binary never shows a wrong text. All files of a package are written at the first jump into it: a temporary name, then a
  rename, mode 0444. A file whose text equals the embedded text is kept; any other is written again. Every editor opens
  such a file without a custom protocol. The reasons: a virtual document would need a client that asks for it, and a
  copy in the project would be seen as the user's code. No new crate: `DefaultHasher` is not stable between Rust
  versions, which does not matter here (the same binary writes and reads).
- An embedded file is a project of its own kind, `Key::Embedded(package)`: its analysis is `analyze_std(package)`, it has
  no diagnostics and no watch. Hover, definition and symbols work in it. `key_of` recognises the directory before the
  other rules. References asked in a user's project include uses in embedded files; a user's name has none there.
- An intrinsic (no source) and a built-in function or element answer a definition with null and send
  `window/showMessage`: the name has no source, and hover shows what there is. A directory that cannot be written answers
  null with a message that gives the path and the reason.
- Hover shows the signature of the name, its doc comment, and its package in italics. A built-in function or element has no
  documentation text in the hover: its signature is all there is. A top-level `let` whose value is a call has a type in
  `query symbols` too.
- The two gaps: an intrinsic has no definition in Kachel, so a jump to it shows a message and no file; the version
  directories of the cache are not removed, so an old binary's files stay until the user deletes the cache.
- Tests: `crates/kachel-cli/tests/lsp.rs` (hover, definition into `std/str` with its read-only file and no diagnostics,
  the unwritable cache, intrinsics, references with the declaration, document and workspace symbols), and
  `crates/kachel-cli/tests/neovim.rs` (the keys `<C-]>` from an import use and `K`).

## Built (#207) (proposed by Claude, accepted by the user 2026-12-24)
- One function, `Query::complete` (`crates/kachel-sema/src/complete.rs`), answers `kachel query complete` and
  `textDocument/completion`. It offers local names, items, imported packages, the prelude, built-in names and keywords, and the
  public contents of a package or the variants of an enum after a dot.
- **The place is read from the tokens before the cursor**, not from the tree: the text there is unfinished, and an error node does not say
  whether a type, a value or a new name was to come. Which blocks are open decides which local names are seen; an item at the
  start of a line closes all blocks, so a missing `end` above does no harm. The names, types and docs come from the analysis.
- **Only what fits the kind of place is offered**: types after a `:`, no names where a new one is written, after a finished operand only
  the keywords that can go on. The type that is expected there is not looked at (#208 does it for enums).
- **A name of the package that is not imported is not offered**, and no import is added.
- The answer is filtered by the letters before the cursor, ignoring case. The client filters further while the word grows
  (`isIncomplete` is false); `sortText` keeps the order of the query: the nearest local names first, keywords last.

## Built (#208) (proposed by Claude, accepted by the user 2026-12-24)
- **Fields.** After a value and a dot its fields are offered with their types, of an open record those that are known; of a vector its
  components. The word at the cursor is left out for an open record, because its use there made it a field.
- **Props.** At the start of an entry of an element the props that it does not set come first, the required ones before the others, then what a
  child can be. `Text` and components take no children, so they get props only. A block such as `hover = {...}` gets the props that a
  modifier can change. Which props are set is read from the tokens, on both sides of the cursor.
- **Variants.** Where the place says that an enum is expected, its variants come first; everything else follows, because a name of that
  type can stand there too. The places: the value of a prop, a declaration with the enum as its type, an argument (also after a pipe), the
  right side of `==` and `!=`, an item or a field of a literal in such a place, and a pattern of `match`. Not yet: the result of a function.
- **A variant is offered as the file must write it**: `Center`, `Align.Center` if an own variant hides it or two enums have it, `geo.Round`
  for an imported package.
- `required` marks a prop that must be set, in the JSON and in the text.

## Built (#209) (proposed by Claude, accepted by the user 2026-12-24)
- **Signature help** (`crates/kachel-sema/src/help.rs`): the innermost call around the cursor, found in the tokens as for the completion
  (`cursor.rs`), so an unfinished call works. The value before a `|>` is the first argument. A named function shows its names and
  types, the inferred ones too; an intrinsic, a variant or a function value shows its type, whose parameters have no names. Inside the
  body of a function that is an argument, and after more arguments than there are parameters, nothing is shown.
- **Inlay hints** are the insertions of `kachel annotate`: accepting that command writes exactly what the hints show, `where` clauses and the
  props type of a component included. So a function that `annotate` leaves out has no hints. A type that is unknown because of a syntax error
  is not shown.
- **Colors** are the color literals of the file, also in broken code, with their alpha; a color picked in the editor becomes a literal
  (`textDocument/colorPresentation`), without an alpha of 1. Computed colors are not shown.
- The plugin calls no function for colors: Neovim 0.12 asks on its own, and an older one does not ask.
- No `kachel query` for the three: an agent gets the same from `query type-at`, `query defs` and `annotate --dry-run`.

## Built (#210) (proposed by Claude, accepted by the user 2026-12-24)
- **Rename** is `Query::rename` in `crates/kachel-sema/src/rename.rs`: the edits come from the references. Before it answers, the
  project is analysed again with the edited texts. It must have no error (`E0040`), and every name must refer to the same
  definition as before (`E0041`). So shadowing needs no rules of its own, and a use that the index missed cannot be broken silently.
- **Refused** are a project with errors (`E0037`), names without one definition in the project (`E0038`, with the reason) and
  invalid names (`E0039`). `pub fn main()` is refused too: `kachel run` finds it by its name. So is a prop whose props type is a named
  type, because it is a field of that type.
- **Shorthand** is written out where only one of its two sides is renamed: `{text}` becomes `{text = label}`, and `Card { title }`
  becomes `Card { heading = title }`. An import without an alias gets ` as NAME`; the directory and the path stay.
- **LSP**: `prepareRename` refuses before the user types a name; a refusal is the error `RequestFailed` with the code and the reason.
- `refs` now also finds a prop that is set by a bare name (`Card { title }`).
- Not renamed: words in comments, and names that other places hold as text (`--component`, `--state`, JSON keys of variants).
- **Found on the way**: a component whose props type is an alias was refused with E0301, although aliases are structural. It is accepted now.

## Built (#211) (proposed by Claude, accepted by the user 2026-12-24)
- **`:Kachel`** is defined in `editors/nvim/plugin/kachel.lua`, its subcommands in `lua/kachel/command.lua`. A command that fails gives
  one message with the reason; a missing binary is named with the way to set it.
- **`annotate`** inserts the inlay hints of the server (#209), not the output of the CLI: the server knows the unsaved text, so no file is
  written and no change is lost. It refuses a file with errors, as the CLI does.
- **`run`** finds the project with the rule of the server. One program runs at a time, because two shells on one screen are in each
  other's way. It does not save, and says so when there are unsaved changes.

## Review of M9 (#213)
- What "Details" proposed was built as written there, except for the points that the "Built" sections name.
- **Delay** (`scripts/lsp-delay.py KACHEL examples/bar 30`, 2026-12-24): release build median 143 ms (maximum 251 ms), 37 ms without the
  100 ms delay; debug build median 204 ms (maximum 467 ms), 93 ms without it. Error nodes, completion and rename did not make it slower
  than in #203 in a way that can be felt, so there is still no incremental analysis.
- **`kachel check`** (release, median of 25 runs) takes 37.5 ms for `examples/bar`, 7.3 ms for `busy`, 43.2 ms for `paper`, 32.3 ms for `xp`,
  the same as before the error nodes.
- **The binary** grows by 921,904 bytes (+2.9 %), from 32,214,488 to 33,136,392 bytes, stripped.
- **Damaged programs.** 1,240 damaged versions of the example shells (cut off, parts deleted, moved or inserted) with 12 requests each
  gave no panic and no internal error.
- **nvf.** The entry of the guide was built with nvf and Neovim 0.12.7, and the format on save was tried in it. The first version of the
  guide used the `inputs` of an nvf module, which are nvf's own; it is corrected.
