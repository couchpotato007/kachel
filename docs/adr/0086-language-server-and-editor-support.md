# 0086: `kachel lsp`, a tree-sitter grammar and a Neovim plugin; no `kachel serve`

Date: 2026-12-23 · Status: accepted (decided by the user in the M9 grilling session). For M9. The points under "Details" are
proposed (decided by Claude, for review). Amends ADR 0010 (point 4).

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

## Details (proposed)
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
