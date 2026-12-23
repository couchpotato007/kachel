-- Settings of a Kachel buffer (ADR 0086). The highlighting, the folds and the text objects come from the tree-sitter
-- grammar when its compiled parser is on the runtime path; the indentation reads the same tree and needs it too.
vim.bo.commentstring = '-- %s'
vim.bo.comments = ':---,:--'
vim.bo.expandtab = true
vim.bo.shiftwidth = 2
vim.bo.softtabstop = 2
vim.bo.indentexpr = "v:lua.require'kachel.indent'.indent()"
vim.bo.indentkeys = 'o,O,=end,=else,=elseif,0),0],0}'

local undo = 'setlocal commentstring< comments< expandtab< shiftwidth< softtabstop< indentexpr< indentkeys<'

local buf = vim.api.nvim_get_current_buf()
local loaded, found = pcall(vim.treesitter.language.add, 'kachel')
if loaded and found then
  vim.treesitter.start(buf, 'kachel')
  vim.wo[0][0].foldmethod = 'expr'
  vim.wo[0][0].foldexpr = 'v:lua.vim.treesitter.foldexpr()'
  if vim.o.foldlevelstart < 0 then
    vim.wo[0][0].foldlevel = 99
  end
  undo = undo .. ' foldmethod< foldexpr< foldlevel< | lua pcall(vim.treesitter.stop)'
else
  vim.notify_once(
    'kachel: the compiled grammar parser/kachel.so is not on the runtime path; highlighting and folds are off. '
      .. 'Run `kachel doc guide editor` for how to add it.',
    vim.log.levels.WARN
  )
end
vim.b.undo_ftplugin = undo

-- The language server (#203): one client for all Kachel buffers, started with the first one.
require('kachel.lsp').start(buf)
