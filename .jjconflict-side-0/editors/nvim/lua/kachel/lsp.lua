-- The language server of Kachel (ADR 0086, #203): `kachel lsp`, one client for all Kachel buffers. The binary is
-- `kachel` from PATH unless `setup({ cmd = ... })` names another; `cmd = false` turns the server off without a message.
local M = {}

M.opts = { cmd = nil, roots = {} }

--- Keeps the options and attaches the open Kachel buffers, so `setup` works before or after the first file is opened.
--- `roots` lists the project roots of the editor's workspace (absolute paths); a file outside them finds its project by
--- the nearest `main.kl`.
function M.setup(opts)
  M.opts = vim.tbl_extend('force', M.opts, opts or {})
  for _, buf in ipairs(vim.api.nvim_list_bufs()) do
    if vim.api.nvim_buf_is_loaded(buf) and vim.bo[buf].filetype == 'kachel' then
      M.start(buf)
    end
  end
end

--- The command `kachel ARGS...` as a list, or nil and the reason when no binary is found. With `cmd = false` the binary
--- is the one on PATH.
function M.command(...)
  local cmd = M.opts.cmd or nil
  local list = type(cmd) == 'table' and vim.deepcopy(cmd) or { cmd or 'kachel' }
  local found = vim.fn.exepath(list[1])
  if found == '' then
    return nil,
      'the binary `' .. list[1] .. "` was not found. Set it with require('kachel').setup({ cmd = '/path/to/kachel' })."
  end
  list[1] = found
  return vim.list_extend(list, { ... })
end

--- Starts the server for `buf` (or attaches the buffer to the running one).
function M.start(buf)
  if M.opts.cmd == false then
    return
  end
  local cmd, missing = M.command('lsp')
  if not cmd then
    vim.notify_once('kachel: only highlighting works: ' .. missing, vim.log.levels.WARN)
    return
  end
  vim.lsp.start({
    name = 'kachel',
    cmd = cmd,
    init_options = { roots = vim.tbl_map(vim.fs.normalize, M.opts.roots or {}) },
    reuse_client = function(client, config)
      return client.name == config.name
    end,
    on_exit = function(code)
      if code ~= 0 then
        vim.schedule(function()
          vim.notify_once(
            'kachel: the language server exited with code ' .. code .. '. An older kachel without `lsp` does this.',
            vim.log.levels.WARN
          )
        end)
      end
    end,
  }, { bufnr = buf })
end

return M
