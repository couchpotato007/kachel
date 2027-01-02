# Editor

The Neovim plugin of Kachel: highlighting, indentation, folds and text objects from the tree-sitter grammar, and diagnostics,
completion, rename and formatting from `kachel lsp` (ADR 0086). It needs Neovim 0.11 or later and sets no keymaps.

## What works without the binary

- The file type `kachel` for `*.kl`, whether or not `kachel` is installed.
- Highlighting from the grammar (`editors/tree-sitter-kachel`), with the compiled parser.
- Indentation: `o`, `O`, `=` and a closing `end`, `else` or `elseif` re-indent by 2 spaces per block. It also works in
  an unfinished file, one without its closing `end`s.
- Folds of functions, components, tests, enums, elements, lambdas and `match`. Folds start open (`zM` closes them).
- Text objects, through `require("kachel").select(name)`: `function.outer`, `function.inner`, `element.outer` and
  `element.inner`. The inner part of a function is its body, the inner part of an element its entries.

Without the compiled parser the file type is still set, and Neovim shows one warning that names `parser/kachel.so`.

## With Nix and nvf

The flake packages the plugin with the compiled grammar as `kachel-nvim`, so Neovim compiles nothing. Add the flake as
an input (for a checkout: `inputs.kachel.url = "git+file:///path/to/kachel";`) and take the package in
`vim.extraPlugins`. In a NixOS or Home Manager configuration that has the `inputs` of your flake as an argument:

```nix
{ inputs, pkgs, ... }: {
  programs.nvf.settings.vim.extraPlugins.kachel = {
    package = inputs.kachel.packages.${pkgs.system}.kachel-nvim;
    # Optional, see "Language server": setup = "require('kachel').setup({ cmd = '/path/to/kachel' })";
  };
}
```

With `nvf.lib.neovimConfiguration` the entry is `vim.extraPlugins.kachel` in one of its `modules`. The argument `inputs` of such a
module is nvf's own and has no `kachel`: write the module in your `flake.nix`, where the `inputs` of your flake are in scope.

Build the package on its own with `nix build .#kachel-nvim` in the repository.

## Without Nix

The plugin directory is `editors/nvim` of the repository. The grammar has to be compiled into it, from the repository
root with `tree-sitter` on the `PATH` (the devshell has it):

```sh
tree-sitter build -o editors/nvim/parser/kachel.so editors/tree-sitter-kachel
```

With lazy.nvim, point the plugin at that directory:

```lua
{
  dir = "/path/to/kachel/editors/nvim",
  ft = "kachel",
}
```

Any other plugin manager works the same way: the directory goes on the runtime path, and `parser/kachel.so` must be in
it.

## Text objects

The plugin sets no keymaps. Map the text objects yourself, for example:

```lua
vim.keymap.set({ "x", "o" }, "af", function() require("kachel").select("function.outer") end)
vim.keymap.set({ "x", "o" }, "if", function() require("kachel").select("function.inner") end)
vim.keymap.set({ "x", "o" }, "ae", function() require("kachel").select("element.outer") end)
vim.keymap.set({ "x", "o" }, "ie", function() require("kachel").select("element.inner") end)
```

With these, `daf` deletes the whole function around the cursor and `vie` selects the entries of an element. `select`
does nothing when there is no such object around the cursor.

## Checking it

`kachel doc guide editor` prints this page. The plugin is tested by `cargo test -p kachel-cli --test neovim` in a
headless Neovim: file type, highlighting, indentation, folds, text objects, the missing parser, the language server and
the commands.

## Language server

The plugin starts `kachel lsp` (`lua/kachel/lsp.lua`) for the first Kachel buffer; one client serves all of them. The
binary is `kachel` from `PATH`. Without it the plugin prints one message that names the path it looked for, and only the
highlighting works. Name another binary, or a list of the binary and its arguments, or turn the server off:

```lua
require('kachel').setup({
  cmd = '/path/to/kachel',               -- or { '/path/to/kachel', ... }; `false` turns the server off
  roots = { '/home/me/projects/bar' },   -- optional: the project roots of your workspace (absolute paths)
})
```

`setup` works before or after the first file is opened; the buffers that are open are attached then. The diagnostics
come while you type, without a save, and a diagnostic's fixes are the quick fixes of `vim.lsp.buf.code_action()`.
A server that exits with a code other than 0 prints one message with the code: an older `kachel` without `lsp` does that.

The server completes names while you type and after a `.`: local names, items, packages and their contents, the fields of
records, the props of elements and components, variants, built-in names and keywords. The plugin sets no completion up: a completion plugin such as blink.cmp or nvim-cmp asks the server on its own, and
without one `<C-x><C-o>` does (`omnifunc`, a default of Neovim).

Formatting (`vim.lsp.buf.format()`) is `kachel fmt` for the text in the editor. It has no settings and keeps your line breaks. To
format on every save, add this autocommand:

```lua
vim.api.nvim_create_autocmd("BufWritePre", {
  pattern = "*.kl",
  callback = function(args)
    vim.lsp.buf.format({ bufnr = args.buf, name = "kachel", timeout_ms = 2000 })
  end,
})
```

With nvf the same goes next to the entry of the plugin (`programs.nvf.settings.vim.autocmds`, or `vim.autocmds` in a module of nvf):

```nix
vim.autocmds = [{
  event = [ "BufWritePre" ];
  pattern = [ "*.kl" ];
  callback = lib.generators.mkLuaInline ''
    function(args)
      vim.lsp.buf.format({ bufnr = args.buf, name = "kachel", timeout_ms = 2000 })
    end
  '';
}];
```

`lib` is an argument of the module (`{ pkgs, lib, ... }:`). A file with a syntax error is saved as it is.

Rename (`grn`, a default of Neovim) changes a name in the whole project, also in files that are not open; `:wa` writes them. What
cannot be renamed safely is refused with a reason, such as a record field (`kachel explain E0038`).

While you write a call, the server gives the signature of the function with the current parameter: in insert mode `<C-s>` shows it (a
default of Neovim). After `|>` the first argument counts as given. The inferred types of named functions without annotations are
inlay hints, which Neovim shows after `vim.lsp.inlay_hint.enable()`. Color literals are shown in their color from Neovim 0.12 on
(`vim.lsp.document_color`, on by default); an older version shows them as plain text.

The server answers hover, definition, references and the symbols. Neovim's LSP defaults reach them: `K` (hover, the
signature in a `kachel` block), `grr` (references), `gO` (the document symbols) and `<C-]>` (definition). `gd` is not a
default. A definition in a standard package opens its file in the cache directory (`$XDG_CACHE_HOME/kachel/std/...`),
read-only. A name Kachel implements itself, such as `str.len`, has no source, and the server says so in a message.

## Commands

- `:Kachel explain [CODE]` shows the text of `kachel explain` in a floating window: for the diagnostic at the cursor (else the first in
  the line), or for a code such as `E0301`. `<Tab>` completes the codes of the buffer.
- `:Kachel annotate` writes the inferred types into the named functions of the buffer, as `kachel annotate` does. It works on the unsaved
  text and does not save; one undo takes the types back. A file with errors is left as it is.
- `:Kachel run` starts the project of the buffer (`kachel run`) in a terminal in a split: the directory of `roots`, else the nearest one
  upwards with a `main.kl`, else the file. The program reads the saved files and reloads when you save. A second `:Kachel run` stops the
  first program.

The commands use the binary of `cmd`, or `kachel` from `PATH`. `annotate` needs the language server.
