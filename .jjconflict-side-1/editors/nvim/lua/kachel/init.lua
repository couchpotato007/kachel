-- The Kachel plugin for Neovim (ADR 0086). It needs Neovim 0.11 or later and sets no keymaps; the user maps the text
-- objects of `select` if wanted (`kachel doc guide editor` shows how).
local M = {}

M.opts = {}

--- Keeps the options and starts the language server (`kachel lsp`, see `kachel.lsp`) for the open Kachel buffers.
--- Nothing needs a call of it: the server starts with the first Kachel buffer.
function M.setup(opts)
  M.opts = vim.tbl_extend('force', M.opts, opts or {})
  require('kachel.lsp').setup(opts or {})
end

--- Selects the smallest text object `name` around the cursor: `function.outer`, `function.inner`, `element.outer` or
--- `element.inner`. Works in visual and operator-pending mode; does nothing when there is no such object.
function M.select(name)
  local buf = vim.api.nvim_get_current_buf()
  local ok, parser = pcall(vim.treesitter.get_parser, buf, 'kachel')
  if not ok or not parser then
    return
  end
  local query = vim.treesitter.query.get('kachel', 'textobjects')
  if not query then
    return
  end
  local tree = parser:parse()[1]
  if not tree then
    return
  end
  local root = tree:root()
  local cursor = vim.api.nvim_win_get_cursor(0)
  local row, col = cursor[1] - 1, cursor[2]

  local best, best_size
  for id, node in query:iter_captures(root, buf, 0, -1) do
    if query.captures[id] == name then
      local sr, sc, er, ec = node:range()
      local inside = (row > sr or (row == sr and col >= sc)) and (row < er or (row == er and col < ec))
      if inside then
        local size = (er - sr) * 100000 + (ec - sc)
        if not best_size or size < best_size then
          best, best_size = { sr, sc, er, ec }, size
        end
      end
    end
  end
  if not best then
    return
  end

  if vim.fn.mode():match('^[vV\22]') then
    vim.cmd('normal! \27')
  end
  vim.api.nvim_win_set_cursor(0, { best[1] + 1, best[2] })
  vim.cmd('normal! v')
  -- The end is exclusive in the tree; the last character is the one before it.
  vim.api.nvim_win_set_cursor(0, { best[3] + 1, math.max(best[4] - 1, 0) })
end

return M
