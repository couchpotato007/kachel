-- The subcommands of `:Kachel` (ADR 0086, #211): `explain [CODE]`, `annotate` and `run`.
local M = {}

local lsp = require('kachel.lsp')

local function fail(message)
  vim.notify('kachel: ' .. message, vim.log.levels.ERROR)
end

--- The command `kachel ARGS...`, or nil with a message when the binary is missing.
local function kachel(...)
  local command, missing = lsp.command(...)
  if not command then
    fail(missing)
  end
  return command
end

--- The code of the diagnostic at the cursor, else of the first one in the line.
local function code_at_cursor()
  local row, col = unpack(vim.api.nvim_win_get_cursor(0))
  row = row - 1
  local in_line
  for _, d in ipairs(vim.diagnostic.get(0)) do
    local last_row, last_col = d.end_lnum or d.lnum, d.end_col or d.col
    if d.code and d.lnum <= row and row <= last_row then
      local after_start = row > d.lnum or col >= d.col
      local before_end = row < last_row or col < last_col
      if after_start and before_end then
        return d.code
      end
      in_line = in_line or d.code
    end
  end
  return in_line
end

--- Shows the text of `kachel explain` in a floating window: of `code`, or of the diagnostic at the cursor.
local function explain(code)
  code = code or code_at_cursor()
  if not code then
    return fail('no diagnostic in this line. Name a code: `:Kachel explain E0301`.')
  end
  local command = kachel('explain', code:upper())
  if not command then
    return
  end
  local started, process = pcall(vim.system, command, { text = true })
  if not started then
    return fail('`' .. command[1] .. '` cannot be started: ' .. tostring(process))
  end
  local result = process:wait()
  if result.code ~= 0 then
    local reason = vim.trim((result.stderr or '') .. (result.stdout or ''))
    return fail(reason ~= '' and reason or ('`kachel explain` ended with code ' .. result.code))
  end
  local lines = vim.split(vim.trim(result.stdout), '\n')
  vim.lsp.util.open_floating_preview(lines, '', { border = 'rounded', focus_id = 'kachel-explain' })
end

--- Writes the inferred types into the buffer, as `kachel annotate` does with the file. The types come from the server, which
--- knows the unsaved text, so nothing is read from or written to the disk, and one undo takes them back.
local function annotate()
  local buf = vim.api.nvim_get_current_buf()
  local client = vim.lsp.get_clients({ bufnr = buf, name = 'kachel' })[1]
  if not client then
    if lsp.opts.cmd ~= false and not kachel() then
      return
    end
    return fail('`:Kachel annotate` needs the language server, which does not run for this buffer.')
  end
  if not vim.bo[buf].modifiable then
    return fail('this buffer cannot be changed.')
  end
  local params = {
    textDocument = vim.lsp.util.make_text_document_params(buf),
    range = {
      start = { line = 0, character = 0 },
      ['end'] = { line = vim.api.nvim_buf_line_count(buf), character = 0 },
    },
  }
  local answer, reason = client:request_sync('textDocument/inlayHint', params, 10000, buf)
  if not answer or answer.err then
    return fail('the language server gave no types: ' .. (reason or answer.err.message))
  end
  -- The server checked the text for the answer, so these are the errors of this text.
  if #vim.diagnostic.get(buf, { severity = vim.diagnostic.severity.ERROR }) > 0 then
    return fail('the file has errors, so its types are not certain. Fix them first.')
  end
  local edits = vim.tbl_map(function(hint)
    return { range = { start = hint.position, ['end'] = hint.position }, newText = hint.label }
  end, answer.result or {})
  if #edits == 0 then
    return vim.notify('kachel: every function has its types already.')
  end
  vim.lsp.util.apply_text_edits(edits, buf, client.offset_encoding)
end

--- What `kachel run` starts for `file`: the longest root of the options that contains it, else the nearest directory upwards
--- with a `main.kl`, else the file. The same rule as in the server.
local function project_of(file)
  local best
  for _, root in ipairs(lsp.opts.roots or {}) do
    root = vim.fs.normalize(root):gsub('(.)/$', '%1')
    if vim.startswith(file, root .. '/') and (not best or #root > #best) then
      best = root
    end
  end
  return best or vim.fs.root(file, 'main.kl') or file
end

-- The terminal of the last `:Kachel run`: its job and buffer.
local running

--- Runs the project of the buffer in a terminal in a split. The program of an earlier call is stopped first.
local function run()
  local buf = vim.api.nvim_get_current_buf()
  if running and buf == running.buf then
    buf = running.source
  end
  local name = vim.api.nvim_buf_is_valid(buf) and vim.api.nvim_buf_get_name(buf) or ''
  if not name:match('%.kl$') then
    return fail('`:Kachel run` runs the project of the current buffer, which is not a `.kl` file.')
  end
  local file = vim.fs.normalize(name)
  local project = project_of(file)
  local command = kachel('run', project)
  if not command then
    return
  end
  for _, other in ipairs(vim.api.nvim_list_bufs()) do
    local path = vim.fs.normalize(vim.api.nvim_buf_get_name(other))
    if vim.bo[other].modified and (path == project or vim.startswith(path, project .. '/')) then
      vim.notify('kachel: the program runs with the saved files; there are unsaved changes.', vim.log.levels.WARN)
      break
    end
  end
  if running then
    vim.fn.jobstop(running.job)
    if vim.api.nvim_buf_is_valid(running.buf) then
      vim.api.nvim_buf_delete(running.buf, { force = true })
    end
    running = nil
  end
  local window = vim.api.nvim_get_current_win()
  vim.cmd('botright new')
  local terminal = vim.api.nvim_get_current_buf()
  local started, job = pcall(vim.fn.jobstart, command, { term = true })
  if not started or job <= 0 then
    vim.api.nvim_buf_delete(terminal, { force = true })
    return fail('`' .. command[1] .. '` cannot be started' .. (started and '.' or ': ' .. tostring(job)))
  end
  running = { job = job, buf = terminal, source = buf }
  -- The terminal shows the last lines, and the cursor stays in the code.
  vim.cmd('normal! G')
  if vim.api.nvim_win_is_valid(window) then
    vim.api.nvim_set_current_win(window)
  end
end

local commands = { explain = explain, annotate = annotate, run = run }

--- Runs `:Kachel ARGS`.
function M.run(args)
  local command = commands[args[1] or '']
  if not command then
    local what = args[1] and ('no subcommand `' .. args[1] .. '`') or 'a subcommand is missing'
    return fail(what .. '. There are `explain [CODE]`, `annotate` and `run`.')
  end
  if #args > (args[1] == 'explain' and 2 or 1) then
    return fail('too many arguments for `:Kachel ' .. args[1] .. '`.')
  end
  command(args[2])
end

--- The subcommands, and after `explain` the codes of the diagnostics in the buffer.
function M.complete(lead, line)
  local words = vim.split(vim.trim(line:sub(1, #line - #lead)), '%s+')
  local found = {}
  if #words == 1 then
    found = vim.tbl_keys(commands)
  elseif #words == 2 and words[2] == 'explain' then
    local codes = {}
    for _, d in ipairs(vim.diagnostic.get(0)) do
      if d.code then
        codes[d.code] = true
      end
    end
    found = vim.tbl_keys(codes)
  end
  table.sort(found)
  return vim.tbl_filter(function(word)
    return vim.startswith(word:lower(), lead:lower())
  end, found)
end

return M
