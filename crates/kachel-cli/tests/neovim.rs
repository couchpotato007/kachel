//! The Neovim plugin of Kachel (ADR 0086, `editors/nvim`) in a headless Neovim: the file type, the highlighting, the
//! indentation, the folds and the text objects, with and without the compiled grammar. The devshell provides `nvim`
//! and `tree-sitter`; without them the tests fail. Each test runs `nvim --headless --clean` with a Lua script that
//! writes its findings as JSON, and the test asserts on them. `nvim` is given a home of its own and a path without a
//! `kachel` binary.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde_json::Value;

const TIME_LIMIT: Duration = Duration::from_secs(30);

const MAIN: &str = "\
fn greet(name)
  let text = \"hi {name}\"
  return text
end

component Card()
  Row {
    gap = 4,
    Label { text = \"a\" }
  }
end
";

fn manifest(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

fn plugin_dir() -> PathBuf {
    manifest("../../editors/nvim")
}

fn grammar_dir() -> PathBuf {
    manifest("../../editors/tree-sitter-kachel")
}

/// The runtime path with the compiled grammar (`parser/kachel.so`), built once per test run with `tree-sitter build`.
fn grammar_runtime() -> &'static Path {
    static GRAMMAR: OnceLock<PathBuf> = OnceLock::new();
    GRAMMAR.get_or_init(|| {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("nvim-grammar");
        let _ = fs::remove_dir_all(&dir);
        let parser = dir.join("parser");
        fs::create_dir_all(&parser).expect("the parser directory can be created");
        fs::create_dir_all(dir.join("cache")).expect("the cache directory can be created");
        let output = Command::new("tree-sitter")
            .args(["build", "-o"])
            .arg(parser.join("kachel.so"))
            .current_dir(grammar_dir())
            .env("XDG_CACHE_HOME", dir.join("cache"))
            .output()
            .expect("`tree-sitter` runs: the tests run in the devshell, which provides it");
        assert!(
            output.status.success(),
            "tree-sitter build failed:\n{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        dir
    })
}

/// The `PATH` without the directories that hold a `kachel` binary.
fn path_without_kachel() -> String {
    std::env::var("PATH")
        .unwrap_or_default()
        .split(':')
        .filter(|dir| !Path::new(dir).join("kachel").exists())
        .collect::<Vec<_>>()
        .join(":")
}

/// Runs `body` in a headless Neovim with the plugin on the runtime path, `main.kl` (and `files`) in a work directory.
/// `body` is Lua; `dir` is the work directory and `out` the table the result is read from. With `grammar`, the compiled
/// grammar is on the runtime path too. Returns `out` as JSON; a Lua error in `body` fails the test.
fn nvim(name: &str, files: &[(&str, &str)], grammar: bool, body: &str) -> Value {
    run(name, files, grammar, false, body)
}

/// `nvim` with the built `kachel` on its `PATH` (a symbolic link in a directory of the work area).
fn nvim_on_path(name: &str, files: &[(&str, &str)], grammar: bool, body: &str) -> Value {
    run(name, files, grammar, true, body)
}

fn run(name: &str, files: &[(&str, &str)], grammar: bool, kachel_on_path: bool, body: &str) -> Value {
    let root = std::env::temp_dir().join(format!("kachel-nvim-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let work = root.join("work");
    let mut all: Vec<(&str, &str)> = vec![("main.kl", MAIN)];
    all.extend(files.iter().copied());
    for (file, text) in &all {
        let path = work.join(file);
        fs::create_dir_all(path.parent().expect("a file has a directory")).expect("the directory can be created");
        fs::write(&path, text).expect("the file can be written");
    }
    for dir in ["home", "config", "data", "state", "cache"] {
        fs::create_dir_all(root.join(dir)).expect("the Neovim directory can be created");
    }
    let script = root.join("script.lua");
    let result = root.join("result.json");
    let examples = manifest("../../examples").canonicalize().expect("examples exists");
    let lua = format!(
        "vim.opt.runtimepath:prepend({plugin:?})\n\
         local grammar = vim.env.KACHEL_NVIM_GRAMMAR\n\
         if grammar then vim.opt.runtimepath:prepend(grammar) end\n\
         vim.cmd('filetype off | filetype plugin indent on')\n\
         vim.cmd('runtime plugin/kachel.lua')\n\
         local dir = {work:?}\n\
         local out = {{}}\n\
         local ok, err = pcall(function()\n{body}\nend)\n\
         if not ok then out.error = tostring(err) end\n\
         vim.fn.writefile({{vim.json.encode(out)}}, {result:?})\n\
         vim.cmd('qa!')\n",
        plugin = plugin_dir(),
        work = work,
        result = result,
    );
    fs::write(&script, lua).expect("the script can be written");

    let path = if kachel_on_path {
        let bin = root.join("bin");
        fs::create_dir_all(&bin).expect("the bin directory can be created");
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_kachel"), bin.join("kachel")).expect("kachel can be linked");
        format!("{}:{}", bin.display(), path_without_kachel())
    } else {
        path_without_kachel()
    };
    let mut command = Command::new("nvim");
    command
        .args(["--headless", "--clean", "-n", "-c"])
        .arg(format!("luafile {}", script.display()))
        .current_dir(&work)
        .env("PATH", path)
        .env("HOME", root.join("home"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_CACHE_HOME", root.join("cache"))
        .env("KACHEL_NVIM_EXAMPLES", &examples)
        .env("TERM", "dumb")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if grammar {
        command.env("KACHEL_NVIM_GRAMMAR", grammar_runtime());
    }
    let mut child = command.spawn().expect("`nvim` starts: the tests run in the devshell, which provides it");
    let started = Instant::now();
    while child.try_wait().expect("the status of nvim can be read").is_none() {
        if started.elapsed() > TIME_LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            panic!("nvim ran longer than {TIME_LIMIT:?} in `{name}`");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let text = fs::read_to_string(&result).unwrap_or_else(|_| panic!("nvim wrote no result in `{name}`"));
    let _ = fs::remove_dir_all(&root);
    let value: Value = serde_json::from_str(&text).expect("the result is JSON");
    if let Some(error) = value.get("error") {
        panic!("the Lua script of `{name}` failed: {error}");
    }
    value
}

/// The lines of the `(row, text)` pairs of `out`, for a failure message.
fn show(value: &Value, key: &str) -> String {
    serde_json::to_string_pretty(&value[key]).expect("a value can be shown")
}

#[test]
fn file_type_highlighting_and_no_binary() {
    let value = nvim(
        "highlight",
        &[],
        true,
        r#"
local function maps(buf)
  local r = {}
  for _, m in ipairs({ 'n', 'x', 'o', 'i' }) do
    local global, local_maps = {}, {}
    for _, k in ipairs(vim.api.nvim_get_keymap(m)) do global[#global + 1] = k.lhs end
    for _, k in ipairs(vim.api.nvim_buf_get_keymap(buf, m)) do local_maps[#local_maps + 1] = k.lhs end
    r[m] = { global = global, buffer = local_maps }
  end
  return r
end
local before = maps(0)
-- The server is off here (`cmd = false`): without a binary it would print its one message (#203).
require('kachel.lsp').setup({ cmd = false })
vim.cmd('messages clear')
vim.cmd.edit(dir .. '/main.kl')
local buf = vim.api.nvim_get_current_buf()
out.keymaps_unchanged = vim.deep_equal(before, maps(buf))
out.filetype = vim.bo.filetype
out.kachel_on_path = vim.fn.executable('kachel')
out.highlighter_active = vim.treesitter.highlighter.active[buf] ~= nil
out.messages = vim.api.nvim_exec2('messages', { output = true }).output
-- {row (1-based), the text whose first occurrence is probed, the expected last capture}
local probes = {
  { 2, 'let', 'keyword' },
  { 6, 'component', 'keyword' },
  { 7, 'Row', 'tag' },
  { 8, 'gap', 'property' },
  { 9, 'Label', 'tag' },
  { 9, 'text', 'property' },
  { 2, '"hi', 'string' },
  { 2, 'name', 'variable' },
}
out.probes = {}
for i, p in ipairs(probes) do
  local line = vim.api.nvim_buf_get_lines(buf, p[1] - 1, p[1], false)[1]
  local col = string.find(line, p[2], 1, true) - 1
  local captures = vim.treesitter.get_captures_at_pos(buf, p[1] - 1, col)
  out.probes[i] = captures[#captures] and captures[#captures].capture or 'none'
end
"#,
    );
    assert_eq!(value["filetype"], "kachel", "the file type of main.kl");
    assert_eq!(value["highlighter_active"], true, "the tree-sitter highlighter is on");
    assert_eq!(value["keymaps_unchanged"], true, "the plugin sets no keymaps");
    assert_eq!(value["kachel_on_path"], 0, "the test runs without a `kachel` binary");
    assert_eq!(value["messages"].as_str().unwrap_or("").trim(), "", "nothing is printed");
    assert_eq!(
        value["probes"],
        serde_json::json!(["keyword", "keyword", "tag", "property", "tag", "property", "string", "variable"]),
        "the last capture at each probe:\n{}",
        show(&value, "probes")
    );
}

#[test]
fn new_lines_are_indented() {
    let value = nvim(
        "indent",
        &[],
        true,
        r#"
-- {the lines before, the keys typed after `o`, the expected new line}
local cases = {
  { { 'fn a()' }, 'ox\27' },
  { { 'Row {' }, 'ox\27' },
  { { 'Row {', '  on_click = fn()' }, 'ox\27' },
  { { 'fn f()', '  array.map(xs, fn(x)' }, 'ox\27' },
  { { 'fn f()', '  let y =' }, 'ox\27' },
  { { 'fn f()', '  if a then' }, 'oelse\27' },
  { { 'fn f()', '  if a then', '  else' }, 'oend\27' },
  { { 'fn f()', '  let x = 1' }, 'ox\27' },
  { { 'fn f()', '  let x = 1 -- this and' }, 'ox\27' },
  { { 'fn f()', '  let x = -- the value' }, 'ox\27' },
  -- A name that starts with a closing word is a name.
  { { 'fn f()', '  let x = 1' }, 'oend_search()\27==' },
}
out.indent = {}
for i, c in ipairs(cases) do
  vim.cmd('enew!')
  vim.bo.filetype = 'kachel'
  vim.api.nvim_buf_set_lines(0, 0, -1, false, c[1])
  vim.api.nvim_win_set_cursor(0, { #c[1], 0 })
  vim.api.nvim_feedkeys(c[2], 'tx', false)
  local lines = vim.api.nvim_buf_get_lines(0, 0, -1, false)
  out.indent[i] = lines[#c[1] + 1] or ''
end
"#,
    );
    assert_eq!(
        value["indent"],
        serde_json::json!(["  x", "  x", "    x", "    x", "    x", "  else", "  end", "  x", "  x", "    x", "  end_search()"]),
        "the new lines after `fn a()`, `Row {{`, `on_click = fn()`, `array.map(xs, fn(x)`, `let y =`, `if a then` with \
         `else` and `end`, in an unfinished file, after a comment at the end of a line, and of a name that starts with `end`:\n{}",
        show(&value, "indent")
    );
}

#[test]
fn reindenting_the_examples_changes_nothing() {
    let value = nvim(
        "reindent",
        &[],
        true,
        r#"
local examples = vim.env.KACHEL_NVIM_EXAMPLES
local files = vim.fn.glob(examples .. '/**/*.kl', false, true)
table.sort(files)
out.files = {}
for _, f in ipairs(files) do
  vim.cmd.edit({ args = { f }, bang = true })
  local before = vim.api.nvim_buf_get_lines(0, 0, -1, false)
  vim.cmd('normal! gg=G')
  local after = vim.api.nvim_buf_get_lines(0, 0, -1, false)
  local changed = {}
  for i = 1, math.max(#before, #after) do
    if before[i] ~= after[i] then changed[#changed + 1] = { i, before[i] or '', after[i] or '' } end
  end
  out.files[#out.files + 1] = { name = f:sub(#examples + 2), changed = changed }
end
"#,
    );
    let files = value["files"].as_array().expect("a list of files");
    assert!(files.len() >= 10, "the examples hold {} .kl files; expected at least 10", files.len());
    let mut report = String::new();
    for file in files {
        let changed = file["changed"].as_array().expect("a list of changed lines");
        report.push_str(&format!("{}: {} line(s) changed\n", file["name"], changed.len()));
        for line in changed {
            report.push_str(&format!("  {}: {:?} -> {:?}\n", line[0], line[1], line[2]));
        }
    }
    eprintln!("reindent of the examples:\n{report}");
    // Every example is indented by the rules already: reindenting changes none of them. A file that a later change of
    // the examples or of the rules makes unstable fails here, with the lines that change.
    for file in files {
        let name = file["name"].as_str().unwrap_or("");
        assert_eq!(file["changed"], serde_json::json!([]), "{name} changes when reindented:\n{report}");
    }
}

#[test]
fn folds() {
    let value = nvim(
        "folds",
        &[],
        true,
        r#"
vim.cmd.edit(dir .. '/main.kl')
-- The component is lines 6 to 11, the element Row lines 7 to 10 (1-based).
-- Neovim computes the folds in the background when the machine is busy.
vim.wait(15000, function() return vim.fn.foldlevel(8) >= 2 end, 20)
out.open = { vim.fn.foldclosed(6), vim.fn.foldclosed(7) }
vim.cmd('normal! zM')
out.closed = { vim.fn.foldclosed(6), vim.fn.foldclosedend(6) }
vim.api.nvim_win_set_cursor(0, { 6, 0 })
vim.cmd('normal! zo')
out.opened = { vim.fn.foldclosed(6), vim.fn.foldclosed(7), vim.fn.foldclosedend(7) }
"#,
    );
    assert_eq!(value["open"], serde_json::json!([-1, -1]), "folds are open at the start");
    assert_eq!(value["closed"], serde_json::json!([6, 11]), "zM closes the component");
    assert_eq!(value["opened"], serde_json::json!([-1, 7, 10]), "zo opens the component; Row stays closed");
}

#[test]
fn text_objects() {
    let value = nvim(
        "objects",
        &[],
        true,
        r#"
vim.cmd.edit(dir .. '/main.kl')
vim.api.nvim_win_set_cursor(0, { 8, 4 })
require('kachel').select('element.inner')
out.entries = table.concat(vim.fn.getregion(vim.fn.getpos('v'), vim.fn.getpos('.'), { type = 'v' }), '\n')
vim.cmd('normal! \27')

vim.cmd('enew!')
vim.cmd.edit({ args = { dir .. '/main.kl' }, bang = true })
vim.keymap.set({ 'x', 'o' }, 'af', function() require('kachel').select('function.outer') end)
vim.api.nvim_win_set_cursor(0, { 2, 2 })
vim.api.nvim_feedkeys('daf', 'x', false)
out.after_daf = vim.api.nvim_buf_get_lines(0, 0, -1, false)
"#,
    );
    assert_eq!(value["entries"], "gap = 4,\n    Label { text = \"a\" }", "element.inner selects the entries");
    let lines = value["after_daf"].as_array().expect("the lines after daf");
    assert_eq!(lines.len(), 8, "daf removes the whole function:\n{}", show(&value, "after_daf"));
    assert_eq!(lines[2], "component Card()", "the component is next:\n{}", show(&value, "after_daf"));
    assert!(!show(&value, "after_daf").contains("greet"), "the function is gone:\n{}", show(&value, "after_daf"));
}

#[test]
fn without_the_grammar() {
    let value = nvim(
        "without",
        &[],
        false,
        r#"
vim.cmd('messages clear')
vim.cmd.edit(dir .. '/main.kl')
out.filetype = vim.bo.filetype
local ok, found = pcall(vim.treesitter.language.add, 'kachel')
out.grammar = ok and found
out.messages = vim.api.nvim_exec2('messages', { output = true }).output
"#,
    );
    assert_eq!(value["filetype"], "kachel", "the file type without the grammar");
    assert!(value["grammar"] != true, "the grammar is not loaded without the runtime path");
    let messages = value["messages"].as_str().unwrap_or("");
    assert_eq!(messages.matches("parser/kachel.so").count(), 1, "one message names the missing parser:\n{messages}");
    assert!(messages.contains("kachel doc guide editor"), "the message names the guide:\n{messages}");
}

// The language server (#203): `kachel lsp` with the built binary, and the messages of the plugin when it is missing.

#[test]
fn lsp_type_error_typed_into_a_buffer_is_a_diagnostic_at_its_place() {
    let value = nvim_on_path(
        "lsp-diagnostic",
        &[],
        false,
        r#"
require('kachel.lsp').setup({})
vim.cmd.edit(dir .. '/scratch.kl')
local buf = vim.api.nvim_get_current_buf()
vim.api.nvim_buf_set_lines(buf, 0, -1, false, { 'fn f()', '  let x: int = true', '  print(x)', 'end' })
vim.wait(15000, function() return #vim.diagnostic.get(buf) > 0 end, 50)
local found = vim.diagnostic.get(buf)
out.count = #found
out.clients = #vim.lsp.get_clients({ name = 'kachel' })
if found[1] then
  out.lnum = found[1].lnum
  out.col = found[1].col
  out.source = found[1].source
  out.code = found[1].code
end
"#,
    );
    assert_eq!(value["clients"], 1, "one client for the buffer: {value}");
    assert_eq!(value["count"], 1, "the typed error is reported without a save: {value}");
    assert_eq!(value["lnum"], 1, "on the second line (0-based): {value}");
    assert_eq!(value["col"], 15, "at `true`: {value}");
    assert_eq!(value["source"], "kachel");
    assert_eq!(value["code"], "E0301");
}

#[test]
fn lsp_missing_binary_prints_one_message_and_highlighting_works() {
    let value = nvim(
        "lsp-missing",
        &[],
        true,
        r#"
local seen = {}
vim.notify_once = function(message) table.insert(seen, message) end
vim.cmd.edit(dir .. '/main.kl')
local buf = vim.api.nvim_get_current_buf()
out.highlighter_active = vim.treesitter.highlighter.active[buf] ~= nil
out.clients = #vim.lsp.get_clients({ name = 'kachel' })
out.messages = seen
"#,
    );
    assert_eq!(value["highlighter_active"], true, "highlighting works without the binary: {value}");
    assert_eq!(value["clients"], 0);
    let messages = value["messages"].as_array().expect("messages");
    assert_eq!(messages.len(), 1, "one message: {messages:?}");
    let text = messages[0].as_str().unwrap_or("");
    assert!(text.contains("`kachel`"), "the message names the binary it looked for: {text}");
    assert!(text.contains("require('kachel').setup({ cmd"), "the message says how to set it: {text}");
}

#[test]
fn lsp_setup_with_a_path_attaches_buffers_opened_before_and_reports_an_exit_code() {
    let value = nvim(
        "lsp-setup",
        &[],
        false,
        &format!(
            r#"
local seen = {{}}
vim.notify = function(message) table.insert(seen, message) end
vim.cmd.edit(dir .. '/main.kl')
local buf = vim.api.nvim_get_current_buf()
require('kachel.lsp').setup({{ cmd = {bin:?} }})
vim.wait(15000, function() return #vim.lsp.get_clients({{ name = 'kachel', bufnr = buf }}) > 0 end, 50)
out.attached = #vim.lsp.get_clients({{ name = 'kachel', bufnr = buf }})
-- A server that exits with an error gives one message with its code.
vim.lsp.stop_client(vim.lsp.get_clients({{ name = 'kachel' }}), true)
vim.wait(15000, function() return #vim.lsp.get_clients({{ name = 'kachel' }}) == 0 end, 50)
require('kachel.lsp').setup({{ cmd = {{ 'false' }} }})
vim.cmd.edit(dir .. '/other.kl')
vim.wait(15000, function() for _, m in ipairs(seen) do if m:find('exited with code', 1, true) then return true end end return false end, 50)
out.messages = seen
"#,
            bin = env!("CARGO_BIN_EXE_kachel")
        ),
    );
    assert_eq!(value["attached"], 1, "the buffer opened before setup is attached: {value}");
    // The other messages are the plugin's own: the grammar is not on this run's path, and `main.kl` was opened before
    // `setup` named a binary. Only the exit is asked for here.
    let messages = value["messages"].as_array().expect("messages");
    let exits: Vec<&str> =
        messages.iter().filter_map(|m| m.as_str()).filter(|m| m.contains("exited with code")).collect();
    assert_eq!(exits.len(), 1, "one message for the exit: {messages:?}");
    assert!(exits[0].contains("code 1"), "the message names the code: {messages:?}");
}

#[test]
fn lsp_definition_from_an_import_use_jumps_to_the_file_and_line() {
    let value = nvim_on_path(
        "lsp-definition",
        &[("cards/cards.kl", "pub enum Tone\n  Calm\n  Loud\nend\n")],
        false,
        r#"
require('kachel.lsp').setup({})
vim.cmd.edit(dir .. '/scratch.kl')
local buf = vim.api.nvim_get_current_buf()
vim.api.nvim_buf_set_lines(buf, 0, -1, false, { 'import "cards"', '', 'let tone: cards.Tone = cards.Calm' })
vim.wait(15000, function() return #vim.lsp.get_clients({ name = 'kachel', bufnr = buf }) > 0 end, 50)
vim.api.nvim_win_set_cursor(0, { 3, 30 })
vim.cmd.normal(vim.keycode('<C-]>'))
vim.wait(15000, function() return vim.api.nvim_buf_get_name(0):find('cards.kl', 1, true) ~= nil end, 50)
out.file = vim.api.nvim_buf_get_name(0)
out.cursor = vim.api.nvim_win_get_cursor(0)
out.readonly = vim.bo.readonly
"#,
    );
    let file = value["file"].as_str().unwrap_or("");
    assert!(file.ends_with("cards/cards.kl"), "the jump opens the file of the variant: {value}");
    assert_eq!(value["cursor"], serde_json::json!([2, 2]), "on `Calm` (line 2, column 2): {value}");
}

#[test]
fn lsp_hover_k_shows_the_signature_and_the_doc_in_a_kachel_block() {
    let value = nvim_on_path(
        "lsp-hover",
        &[],
        true,
        r#"
require('kachel.lsp').setup({})
vim.cmd.edit(dir .. '/scratch.kl')
local buf = vim.api.nvim_get_current_buf()
vim.api.nvim_buf_set_lines(buf, 0, -1, false, { '--- Doubles a number.', 'fn twice(n: int): int', '  n * 2', 'end', '', 'let total = twice(2)' })
vim.wait(15000, function() return #vim.lsp.get_clients({ name = 'kachel', bufnr = buf }) > 0 end, 50)
vim.api.nvim_win_set_cursor(0, { 6, 14 })
vim.cmd.normal('K')
local float
vim.wait(15000, function()
  for _, w in ipairs(vim.api.nvim_list_wins()) do
    if vim.api.nvim_win_get_config(w).relative ~= '' then
      float = w
      return true
    end
  end
  return false
end, 50)
if float then
  local fbuf = vim.api.nvim_win_get_buf(float)
  out.float = table.concat(vim.api.nvim_buf_get_lines(fbuf, 0, -1, false), '\n')
  -- The fence `kachel` of the hover is a language of its own: the markdown parser injects the kachel parser.
  local ok, parser = pcall(vim.treesitter.get_parser, fbuf, 'markdown')
  if ok then
    parser:parse(true)
    out.kachel_block = parser:children()['kachel'] ~= nil
  end
end
"#,
    );
    let text = value["float"].as_str().unwrap_or("");
    assert!(text.contains("fn twice(n: int): int"), "the signature is in the hover: {value}");
    assert!(text.contains("Doubles a number."), "the doc is in the hover: {value}");
    assert_eq!(value["kachel_block"], true, "the fence is `kachel`, highlighted by the grammar: {value}");
}

#[test]
fn lsp_completion_suggests_the_contents_of_a_package_after_a_dot() {
    let value = nvim_on_path(
        "lsp-completion",
        &[],
        false,
        r#"
require('kachel.lsp').setup({})
vim.cmd.edit(dir .. '/scratch.kl')
local buf = vim.api.nvim_get_current_buf()
vim.api.nvim_buf_set_lines(buf, 0, -1, false, { 'import "std/math"', '', 'let a = math.' })
vim.wait(15000, function() return #vim.lsp.get_clients({ name = 'kachel', bufnr = buf }) > 0 end, 50)
-- A text or a function, by the version of Neovim.
out.omnifunc = vim.bo[buf].omnifunc ~= ''
local answer = vim.lsp.buf_request_sync(buf, 'textDocument/completion', {
  textDocument = vim.lsp.util.make_text_document_params(buf),
  position = { line = 2, character = 13 },
}, 15000)
out.labels = {}
for _, response in pairs(answer or {}) do
  for _, item in ipairs((response.result or {}).items or {}) do
    table.insert(out.labels, item.label)
  end
end
"#,
    );
    let labels = value["labels"].as_array().cloned().unwrap_or_default();
    assert!(labels.contains(&serde_json::json!("sqrt")), "`math.` suggests `sqrt`: {value}");
    assert_eq!(value["omnifunc"], true, "`<C-x><C-o>` asks the server: {value}");
}

/// The script of the two color tests: a file with a color, an inlay hint and a signature. `out.colors` is the number of the
/// marks of the document colors.
const COLORS: &str = r#"
require('kachel.lsp').setup({})
vim.cmd.edit(dir .. '/scratch.kl')
local buf = vim.api.nvim_get_current_buf()
vim.api.nvim_buf_set_lines(buf, 0, -1, false, { 'let red = #ff0000', '', 'fn twice(n)', '  n * 2', 'end' })
vim.wait(15000, function() return #vim.lsp.get_clients({ name = 'kachel', bufnr = buf }) > 0 end, 50)
vim.lsp.inlay_hint.enable(true, { bufnr = buf })
local function marks(pattern)
  local count = 0
  for name, ns in pairs(vim.api.nvim_get_namespaces()) do
    if name:find(pattern) then
      count = count + #vim.api.nvim_buf_get_extmarks(buf, ns, 0, -1, {})
    end
  end
  return count
end
vim.wait(15000, function() return #vim.lsp.inlay_hint.get({ bufnr = buf }) == 2 end, 50)
if not without_colors then
  vim.wait(15000, function()
    -- Neovim sets the marks when it draws the window.
    vim.cmd('redraw!')
    return marks('document_color') > 0
  end, 50)
end
out.hints = #vim.lsp.inlay_hint.get({ bufnr = buf })
out.colors = marks('document_color')
out.has_colors = vim.fn.has('nvim-0.12') == 1
out.errmsg = vim.v.errmsg
"#;

#[test]
fn lsp_colors_and_hints_are_shown() {
    let value = nvim_on_path("lsp-colors", &[], false, &format!("local without_colors = false\n{COLORS}"));
    assert_eq!(value["hints"], 2, "the parameter and the result of `twice`: {value}");
    // Neovim has document colors since 0.12.
    assert!(value["has_colors"] == false || value["colors"] != 0, "the color is marked: {value}");
    assert_eq!(value["errmsg"], "", "{value}");
}

#[test]
fn lsp_works_in_a_neovim_without_document_colors() {
    // The module is replaced by an empty one before the first client starts, so nothing asks for the colors.
    let missing = "local without_colors = true\npackage.preload['vim.lsp.document_color'] = function() return {} end\n";
    let value = nvim_on_path("lsp-no-colors", &[], false, &format!("{missing}{COLORS}"));
    assert_eq!(value["hints"], 2, "the other features work: {value}");
    assert_eq!(value["colors"], 0, "{value}");
    assert_eq!(value["errmsg"], "", "{value}");
}

/// Collects the messages of the plugin, and waits for the server and for its diagnostics.
const COMMANDS: &str = r#"
local messages = {}
vim.notify = function(message) table.insert(messages, message) end
local function last(command)
  messages = {}
  vim.cmd(command)
  return table.concat(messages, '\n')
end
local function open(file, lines)
  vim.cmd.edit(dir .. '/' .. file)
  local buf = vim.api.nvim_get_current_buf()
  if lines then vim.api.nvim_buf_set_lines(buf, 0, -1, false, lines) end
  vim.wait(15000, function() return #vim.lsp.get_clients({ name = 'kachel', bufnr = buf }) > 0 end, 20)
  return buf
end
local function float()
  for _, win in ipairs(vim.api.nvim_list_wins()) do
    if vim.api.nvim_win_get_config(win).relative ~= '' then
      return table.concat(vim.api.nvim_buf_get_lines(vim.api.nvim_win_get_buf(win), 0, -1, false), '\n')
    end
  end
  return ''
end
"#;

#[test]
fn command_explain_shows_the_text_of_a_code() {
    let body = r#"
local buf = open('scratch.kl', { 'let a: int = "x"', 'let b = 1', 'let c = missing' })
vim.wait(15000, function() return #vim.diagnostic.get(buf) == 2 end, 20)
out.codes = vim.fn.getcompletion('Kachel explain ', 'cmdline')
vim.api.nvim_win_set_cursor(0, { 1, 14 })
vim.cmd('Kachel explain')
out.at_cursor = float()
vim.cmd('fclose!')
vim.cmd('Kachel explain e0012')
out.named = float()
vim.cmd('fclose!')
vim.api.nvim_win_set_cursor(0, { 2, 0 })
out.nothing = last('Kachel explain')
out.unknown = last('Kachel explain E9999')
"#;
    let value = nvim_on_path("command-explain", &[], false, &format!("{COMMANDS}{body}"));
    assert_eq!(value["codes"].as_array().map(Vec::len), Some(2), "the codes in the buffer: {value}");
    assert!(value["at_cursor"].as_str().is_some_and(|t| t.starts_with("E0301")), "{value}");
    assert!(value["named"].as_str().is_some_and(|t| t.starts_with("E0012")), "{value}");
    assert!(value["nothing"].as_str().is_some_and(|t| t.contains("no diagnostic in this line")), "{value}");
    assert!(value["unknown"].as_str().is_some_and(|t| t.contains("E9999")), "{value}");
}

#[test]
fn command_annotate_writes_the_types_into_the_unsaved_text() {
    let body = r#"
local buf = open('scratch.kl', { '-- not saved', 'fn twice(n)', '  n * 2', 'end' })
-- The text above is an undo step of its own.
vim.cmd('let &undolevels = &undolevels')
vim.cmd('Kachel annotate')
out.annotated = vim.api.nvim_buf_get_lines(buf, 0, -1, false)
out.on_disk = vim.fn.filereadable(dir .. '/scratch.kl')
out.again = last('Kachel annotate')
vim.cmd('undo')
out.undone = vim.api.nvim_buf_get_lines(buf, 0, -1, false)
vim.api.nvim_buf_set_lines(buf, -1, -1, false, { 'let a: int = ""' })
out.errors = last('Kachel annotate')
out.unchanged = vim.api.nvim_buf_get_lines(buf, 1, 2, false)
"#;
    let value = nvim_on_path("command-annotate", &[], false, &format!("{COMMANDS}{body}"));
    let annotated = serde_json::json!(["-- not saved", "fn twice(n: int): int", "  n * 2", "end"]);
    assert_eq!(value["annotated"], annotated);
    assert_eq!(value["on_disk"], 0, "nothing is written to the disk");
    assert!(value["again"].as_str().is_some_and(|t| t.contains("already")), "{value}");
    assert_eq!(value["undone"][1], "fn twice(n)", "one undo takes all types back");
    assert!(value["errors"].as_str().is_some_and(|t| t.contains("has errors")), "{value}");
    assert_eq!(value["unchanged"][0], "fn twice(n)");
}

#[test]
fn command_run_starts_the_project_in_a_split() {
    let body = r#"
local function text(buf) return table.concat(vim.api.nvim_buf_get_lines(buf, 0, -1, false), '\n') end
local function terminals()
  return vim.tbl_filter(function(b) return vim.bo[b].buftype == 'terminal' end, vim.api.nvim_list_bufs())
end
-- A file in a package of the project: the project is the directory above with the `main.kl`.
local buf = open('shell/geo/shapes.kl')
vim.cmd('Kachel run')
out.windows = #vim.api.nvim_tabpage_list_wins(0)
out.same_buffer = vim.api.nvim_get_current_buf() == buf
local terminal = terminals()[1]
vim.wait(15000, function() return text(terminal):find('area') ~= nil end, 20)
out.output = text(terminal)
vim.api.nvim_buf_set_lines(buf, 0, 0, false, { '-- a change' })
out.unsaved = last('Kachel run')
out.terminals = #terminals()
vim.cmd('enew!')
out.no_file = last('Kachel run')
"#;
    let files = [
        ("shell/main.kl", "import \"geo\"\n\npub fn main()\n  print(\"area {geo.area(3)}\")\nend\n"),
        ("shell/geo/shapes.kl", "pub fn area(side: int): int\n  side * side\nend\n"),
    ];
    let value = nvim_on_path("command-run", &files, false, &format!("{COMMANDS}{body}"));
    assert!(value["output"].as_str().is_some_and(|t| t.contains("area 9")), "{value}");
    assert_eq!(value["windows"], 2, "the terminal is in a split");
    assert_eq!(value["same_buffer"], true, "the cursor stays in the code");
    assert!(value["unsaved"].as_str().is_some_and(|t| t.contains("unsaved changes")), "{value}");
    assert_eq!(value["terminals"], 1, "a second run takes the place of the first");
    assert!(value["no_file"].as_str().is_some_and(|t| t.contains("not a `.kl` file")), "{value}");
}

#[test]
fn commands_complete_and_say_what_is_wrong() {
    let body = r#"
vim.cmd.edit(dir .. '/main.kl')
out.all = vim.fn.getcompletion('Kachel ', 'cmdline')
out.some = vim.fn.getcompletion('Kachel a', 'cmdline')
out.unknown = last('Kachel format')
out.none = last('Kachel')
out.explain = last('Kachel explain E0301')
out.annotate = last('Kachel annotate')
out.run = last('Kachel run')
out.windows = #vim.api.nvim_tabpage_list_wins(0)
require('kachel').setup({ cmd = '/no/such/kachel' })
out.path = last('Kachel run')
"#;
    let value = nvim("command-missing", &[], false, &format!("{COMMANDS}{body}"));
    assert_eq!(value["all"], serde_json::json!(["annotate", "explain", "run"]));
    assert_eq!(value["some"], serde_json::json!(["annotate"]));
    assert!(value["unknown"].as_str().is_some_and(|t| t.contains("no subcommand `format`")), "{value}");
    assert!(value["none"].as_str().is_some_and(|t| t.contains("a subcommand is missing")), "{value}");
    for command in ["explain", "annotate", "run"] {
        let message = value[command].as_str().unwrap_or_default();
        assert!(message.contains("the binary `kachel` was not found"), "{command}: {value}");
    }
    assert_eq!(value["windows"], 1, "no empty terminal is left");
    assert!(value["path"].as_str().is_some_and(|t| t.contains("/no/such/kachel")), "{value}");
}

#[test]
fn a_save_formats_the_buffer_with_the_autocommand_of_the_guide() {
    let guide = fs::read_to_string(manifest("../../docs/guides/editor.md")).expect("the guide");
    let from = guide.find("vim.api.nvim_create_autocmd(\"BufWritePre\"").expect("the autocommand of the guide");
    let command = &guide[from..from + guide[from..].find("```").expect("the end of the block")];
    let body = format!(
        r#"{command}
local buf = open('scratch.kl', {{ 'fn f(x)', 'x+1', 'end' }})
vim.cmd('silent write')
out.formatted = vim.fn.readfile(dir .. '/scratch.kl')
vim.api.nvim_buf_set_lines(buf, 0, -1, false, {{ 'fn f(' }})
vim.cmd('silent write')
out.broken = vim.fn.readfile(dir .. '/scratch.kl')
"#
    );
    let value = nvim_on_path("format-on-save", &[], false, &format!("{COMMANDS}{body}"));
    assert_eq!(value["formatted"], serde_json::json!(["fn f(x)", "  x + 1", "end"]));
    assert_eq!(value["broken"], serde_json::json!(["fn f("]), "a syntax error does not stop the save");
}
