-- The indentation of a Kachel buffer (ADR 0086): the `indentexpr` of the ftplugin. It walks the tokens of the tree
-- (the leaves), so that it works while the code is unfinished: the openers and closers are counted, not the
-- parse. Each opener on the stack has its line; the indent of a line is that of the opener plus one block.
local M = {}

local item_words = {
  fn = true, component = true, let = true, type = true, enum = true, test = true,
  import = true, pub = true, ['local'] = true,
}

--- 'open', 'close' or nil for a token (a leaf of the tree).
local function classify(node)
  -- A token that the parser inserted to recover (a MISSING `end`) is not in the code.
  if node:missing() then
    return nil
  end
  local kind = node:type()
  local parent = node:parent()
  local parent_kind = parent and parent:type() or ''
  -- The braces of an interpolation in a string do not count.
  if parent_kind == 'interpolation' then
    return nil
  end
  if kind == '(' or kind == '[' or kind == '{' then
    return 'open'
  end
  if kind == ')' or kind == ']' or kind == '}' or kind == 'end' then
    return 'close'
  end
  -- A function type (`fn(int) -> int`) has no `end`; the guard of an arm is no block.
  if kind == 'fn' then
    if parent_kind == 'function_type' then
      return nil
    end
    return 'open'
  end
  if kind == 'if' then
    if parent_kind == 'arm' then
      return nil
    end
    return 'open'
  end
  if kind == 'component' or kind == 'do' or kind == 'match' or kind == 'enum' or kind == 'test' then
    return 'open'
  end
  return nil
end

--- Calls `visit` for every leaf that starts in the rows `first` up to `last` (0-based, `last` excluded), in order.
local function each_leaf(node, first, last, visit)
  local start_row, _, end_row = node:range()
  if end_row < first or start_row >= last then
    return
  end
  if node:child_count() == 0 then
    if start_row >= first then
      visit(node)
    end
    return
  end
  for i = 0, node:child_count() - 1 do
    each_leaf(node:child(i), first, last, visit)
  end
end

--- The rows of the openers that are not closed at row `last`, counting from row `first`.
local function openers_between(root, first, last)
  local stack = {}
  each_leaf(root, first, last, function(leaf)
    local kind = classify(leaf)
    if kind == 'open' then
      stack[#stack + 1] = (leaf:range())
    elseif kind == 'close' and #stack > 0 then
      stack[#stack] = nil
    end
  end)
  return stack
end

-- The line ends with a binary operator, `=`, `=>` or `~`: the expression goes on.
local ending_operators = { '=>', '==', '!=', '<=', '>=', '..', '|>', '=', '~', '+', '-', '*', '/', '%', '<', '>' }

local function continues(previous)
  local text = previous:gsub('%s+$', '')
  for _, op in ipairs(ending_operators) do
    if text:sub(-#op) == op then
      return true
    end
  end
  return text:match('%f[%w_]and$') ~= nil or text:match('%f[%w_]or$') ~= nil
end

-- The line starts with `|>`, `..`, `~`, `and`, `or`, or a binary operator other than `-`.
local starting_operators = { '|>', '..', '~', '==', '!=', '<=', '>=', '<', '>', '+', '*', '/', '%' }

local function continued_here(line)
  local text = line:match('^%s*(.-)$')
  for _, op in ipairs(starting_operators) do
    if text:sub(1, #op) == op then
      return true
    end
  end
  return text:match('^and%f[^%w_]') ~= nil or text:match('^or%f[^%w_]') ~= nil
end

--- `text`, the line at `row`, without the comment at its end: the words of a comment are not code.
local function without_comment(root, row, text)
  each_leaf(root, row, row + 1, function(leaf)
    local kind = leaf:type()
    if kind == 'comment' or kind == 'doc_comment' then
      local _, col = leaf:range()
      text = text:sub(1, col)
    end
  end)
  return text
end

--- The `indentexpr`: the indent of line `v:lnum`, or -1 (let Vim decide) inside a string or without the parser.
function M.indent()
  local lnum = vim.v.lnum
  local buf = vim.api.nvim_get_current_buf()
  local ok, parser = pcall(vim.treesitter.get_parser, buf, 'kachel')
  if not ok or not parser then
    return -1
  end
  local tree = parser:parse()[1]
  if not tree then
    return -1
  end
  local root = tree:root()
  local row = lnum - 1
  local line = vim.api.nvim_buf_get_lines(buf, row, row + 1, false)[1] or ''

  local first = line:find('%S')
  if first then
    local node = root:named_descendant_for_range(row, first - 1, row, first - 1)
    while node do
      if node:type() == 'string' then
        return -1
      end
      node = node:parent()
    end
  end

  -- The walk starts at the last line before this one that starts in column 1 with an item keyword.
  local start = 0
  for l = row - 1, 0, -1 do
    local text = vim.api.nvim_buf_get_lines(buf, l, l + 1, false)[1] or ''
    local word = text:match('^([%l_]+)')
    if word and item_words[word] then
      start = l
      break
    end
  end

  local stack = openers_between(root, start, row)
  local indent = 0
  if #stack > 0 then
    local top = vim.fn.indent(stack[#stack] + 1)
    local word = line:match('^%s*([%w_]+)')
    local closes = word == 'end' or word == 'else' or word == 'elseif' or line:match('^%s*[%)%]}]') ~= nil
    indent = closes and top or top + 2
  end

  -- One step more when the previous non-blank line goes on, or this line continues the one before. A line that is only
  -- a comment is skipped: its words are not code.
  local previous
  for l = row - 1, 0, -1 do
    local text = vim.api.nvim_buf_get_lines(buf, l, l + 1, false)[1] or ''
    if text:find('%S') and not text:match('^%s*%-%-') then
      previous = without_comment(root, l, text)
      break
    end
  end
  if (previous and continues(previous)) or continued_here(line) then
    indent = indent + 2
  end
  return indent
end

return M
