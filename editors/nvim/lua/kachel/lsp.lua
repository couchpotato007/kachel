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

--- The command of the server, or nil with a message when no binary is found.
local function command()
  local cmd = M.opts.cmd
  if type(cmd) == 'table' then
    local list = vim.deepcopy(cmd)
    table.insert(list, 'lsp')
    return list
  end
  local path = cmd or 'kachel'
  local found = cmd and path or vim.fn.exepath('kachel')
  if found == '' or vim.fn.executable(found) == 0 then
    vim.notify_once(
      "kachel: the binary `" .. path .. "` was not found, so only highlighting works. "
        .. "Set it with require('kachel').setup({ cmd = '/path/to/kachel' }).",
      vim.log.levels.WARN
    )
    return nil
  end
  return { found, 'lsp' }
end

--- Starts the server for `buf` (or attaches the buffer to the running one).
function M.start(buf)
  if M.opts.cmd == false then
    return
  end
  local cmd = command()
  if not cmd then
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
