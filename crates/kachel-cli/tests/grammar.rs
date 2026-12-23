//! The tree-sitter grammar for editors (ADR 0086, `editors/tree-sitter-kachel`) agrees with the
//! compiler's parser: every file the compiler accepts parses without error in the grammar, the
//! corpus holds, the checked-in parser is the one `grammar.js` generates, the highlight queries
//! of the Neovim plugin capture what they should, and every keyword of the language is reserved
//! and highlighted. The tests run `tree-sitter` from the devshell; without it they fail.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use kachel_syntax::KEYWORDS;

fn manifest(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

fn grammar_dir() -> PathBuf {
    manifest("../../editors/tree-sitter-kachel")
}

fn highlights_query() -> PathBuf {
    manifest("../../editors/nvim/queries/kachel/highlights.scm")
}

/// A directory of one test. Its `cache` is the `XDG_CACHE_HOME` of every `tree-sitter` call, so
/// that tests do not share a cache; it is removed when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("kachel-grammar-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("cache")).expect("a scratch directory can be created");
        Scratch(dir)
    }

    fn cache(&self) -> PathBuf {
        self.0.join("cache")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Runs `tree-sitter ARGS` in the grammar's directory.
fn tree_sitter(scratch: &Scratch, args: &[&str]) -> Output {
    Command::new("tree-sitter")
        .args(args)
        .current_dir(grammar_dir())
        .env("XDG_CACHE_HOME", scratch.cache())
        .env("NO_COLOR", "1")
        .output()
        .unwrap_or_else(|e| {
            panic!(
                "cannot run `tree-sitter` ({e}): the grammar tests need it on PATH; run them in the devshell \
                 (`nix develop`), which provides it"
            )
        })
}

fn text_of(output: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
}

/// The `.kl` files below `dir`, skipping hidden directories and `target`.
fn collect_kl(dir: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries {
        let path = entry.expect("a directory entry can be read").path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if path.is_dir() {
            if !name.starts_with('.') && name != "target" {
                collect_kl(&path, files);
            }
        } else if path.extension().is_some_and(|e| e == "kl") {
            files.push(path);
        }
    }
}

/// Parses the files with `tree-sitter parse` and returns each error as (file, row, column), both
/// 0-based, where the columns are bytes.
fn tree_sitter_errors(scratch: &Scratch, files: &[PathBuf]) -> Vec<(PathBuf, usize, usize)> {
    let list = scratch.0.join("paths.txt");
    let text: String = files.iter().map(|f| format!("{}\n", f.display())).collect();
    fs::write(&list, text).expect("the path list can be written");
    let output = tree_sitter(scratch, &["parse", "--quiet", "--paths", list.to_str().unwrap()]);
    let report = text_of(&output);
    let mut errors = Vec::new();
    for line in report.lines() {
        let Some((file, summary)) = line.split_once('\t') else { continue };
        for marker in ["(ERROR", "(MISSING"] {
            for (at, _) in summary.match_indices(marker) {
                // The position follows the node name: `(ERROR [13, 26] - [13, 27])`.
                let after = &summary[at..];
                let Some(open) = after.find('[') else { continue };
                let Some((position, _)) = after[open + 1..].split_once(']') else { continue };
                if let Some((row, column)) = position.split_once(", ") {
                    if let (Ok(row), Ok(column)) = (row.parse::<usize>(), column.parse::<usize>()) {
                        errors.push((PathBuf::from(file), row, column));
                    }
                }
            }
        }
    }
    errors
}

#[test]
fn every_valid_file_parses() {
    let scratch = Scratch::new("valid");

    // The error of the tree-sitter check is reported for a file that is wrong, so the check can fail.
    let broken = scratch.0.join("broken.kl");
    fs::write(&broken, "fn a() 1 2 = = end\n").expect("the broken file can be written");
    let reported = tree_sitter_errors(&scratch, std::slice::from_ref(&broken));
    assert!(!reported.is_empty(), "tree-sitter does not report the errors of `fn a() 1 2 = = end`");

    let root = manifest("../..");
    let mut files = Vec::new();
    for dir in ["examples", "tests/golden", "crates"] {
        collect_kl(&root.join(dir), &mut files);
    }
    files.sort();
    let valid: Vec<PathBuf> = files
        .into_iter()
        .filter(|file| {
            // A file that is not UTF-8 is not a program: the compiler rejects it as well.
            let Ok(source) = fs::read_to_string(file) else { return false };
            let (_, errors, _) = kachel_syntax::parse(&source);
            errors.is_empty()
        })
        .collect();
    assert!(valid.len() > 300, "only {} valid .kl files were found; expected more than 300", valid.len());

    let errors = tree_sitter_errors(&scratch, &valid);
    if !errors.is_empty() {
        let mut message = format!(
            "{} error(s) in files that the compiler accepts (the grammar must parse them without ERROR or MISSING):\n",
            errors.len()
        );
        for (file, row, column) in &errors {
            let source = fs::read_to_string(file).unwrap_or_default();
            let line = source.lines().nth(*row).unwrap_or("");
            message.push_str(&format!("{}:{}:{}: {}\n", file.display(), row + 1, column + 1, line));
        }
        panic!("{message}");
    }
}

#[test]
fn corpus() {
    let scratch = Scratch::new("corpus");
    let output = tree_sitter(&scratch, &["test"]);
    assert!(output.status.success(), "tree-sitter test failed:\n{}", text_of(&output));
}

#[test]
fn generated_parser_is_current() {
    let scratch = Scratch::new("generated");
    let out = scratch.0.join("generated");
    fs::create_dir_all(&out).expect("the output directory can be created");
    let output =
        tree_sitter(&scratch, &["generate", "--js-runtime", "native", "-o", out.to_str().unwrap(), "grammar.js"]);
    assert!(output.status.success(), "tree-sitter generate failed:\n{}", text_of(&output));

    let checked_in = grammar_dir().join("src");
    let mut names = vec!["parser.c".to_string(), "grammar.json".to_string(), "node-types.json".to_string()];
    for entry in fs::read_dir(checked_in.join("tree_sitter")).expect("src/tree_sitter exists") {
        let name = entry.expect("a directory entry can be read").file_name();
        names.push(format!("tree_sitter/{}", name.to_string_lossy()));
    }
    let mut stale = Vec::new();
    for name in &names {
        let generated = fs::read(out.join(name)).unwrap_or_default();
        let current = fs::read(checked_in.join(name)).unwrap_or_default();
        if generated.is_empty() || generated != current {
            stale.push(name.clone());
        }
    }
    assert!(
        stale.is_empty(),
        "src/ is not what grammar.js generates ({}); run `tree-sitter generate --js-runtime native` in \
         editors/tree-sitter-kachel and check in src/",
        stale.join(", ")
    );
}

static SAMPLES: AtomicUsize = AtomicUsize::new(0);

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The first place of `token` in `text` that is not inside a longer word (a word token only).
fn find_token(text: &str, token: &str) -> Option<usize> {
    text.match_indices(token).map(|(at, _)| at).find(|&at| {
        let before = !token.starts_with(is_word) || text[..at].chars().next_back().map_or(true, |c| !is_word(c));
        let after = !token.ends_with(is_word) || text[at + token.len()..].chars().next().map_or(true, |c| !is_word(c));
        before && after
    })
}

/// (row, byte column) of an offset of `text`.
fn position(text: &str, offset: usize) -> (usize, usize) {
    let before = &text[..offset];
    let row = before.matches('\n').count();
    let line_start = before.rfind('\n').map_or(0, |at| at + 1);
    (row, offset - line_start)
}

struct Capture {
    pattern: usize,
    name: String,
    start: (usize, usize),
    end: (usize, usize),
}

/// A line of `tree-sitter query --captures`, such as
/// `    pattern: 41, capture: 27 - keyword, start: (0, 0), end: (0, 2), text: ...`.
fn parse_capture(line: &str) -> Option<Capture> {
    let rest = line.trim().strip_prefix("pattern:")?;
    let (pattern, rest) = rest.split_once(", capture: ")?;
    let (_, rest) = rest.split_once(" - ")?;
    let (name, rest) = rest.split_once(", start: (")?;
    let (start, rest) = rest.split_once("), end: (")?;
    let (end, _) = rest.split_once(')')?;
    let pair = |s: &str| -> Option<(usize, usize)> {
        let (a, b) = s.split_once(", ")?;
        Some((a.parse().ok()?, b.parse().ok()?))
    };
    Some(Capture {
        pattern: pattern.trim().parse().ok()?,
        name: name.to_string(),
        start: pair(start)?,
        end: pair(end)?,
    })
}

/// The capture that highlights `token` in `text`: among the captures that cover the token, the
/// innermost node wins, and among those on one node the last pattern of the query wins. The
/// captures for spell checking are not highlights and are left out.
fn highlight_of(scratch: &Scratch, text: &str, token: &str) -> String {
    let offset = find_token(text, token).unwrap_or_else(|| panic!("`{token}` is not in the sample"));
    let start = position(text, offset);
    let end = position(text, offset + token.len());
    let number = SAMPLES.fetch_add(1, Ordering::Relaxed);
    let file = scratch.0.join(format!("sample-{number}.kl"));
    fs::write(&file, text).expect("the sample can be written");
    let query = highlights_query();
    let output = tree_sitter(scratch, &["query", "--captures", query.to_str().unwrap(), file.to_str().unwrap()]);
    assert!(output.status.success(), "tree-sitter query failed:\n{}", text_of(&output));
    let report = String::from_utf8_lossy(&output.stdout).to_string();
    let captures: Vec<Capture> = report
        .lines()
        .filter_map(parse_capture)
        .filter(|c| c.name != "spell" && c.start <= start && c.end >= end)
        .collect();
    captures
        .into_iter()
        .max_by_key(|c| (c.start, std::cmp::Reverse(c.end), c.pattern))
        .map(|c| c.name)
        .unwrap_or_else(|| panic!("no capture covers `{token}` in:\n{text}\n{report}"))
}

#[test]
fn highlights() {
    let scratch = Scratch::new("highlights");
    let cases: &[(&str, &str, &str)] = &[
        ("fn f()\n  let x = 1\nend\n", "let", "keyword"),
        ("fn f()\n  let s = \"hi\"\nend\n", "\"hi\"", "string"),
        ("fn f()\n  let n = 42\nend\n", "42", "number"),
        ("fn f()\n  let n = 1.5\nend\n", "1.5", "number.float"),
        ("fn f()\n  let w = 12px\nend\n", "12px", "number"),
        ("fn f()\n  let t = 300ms\nend\n", "300ms", "number"),
        ("fn f()\n  let c = #ff8800\nend\n", "#ff8800", "string.special"),
        ("fn f()\n  let x = 1 -- note\nend\n", "-- note", "comment"),
        ("--- note\nfn f()\nend\n", "--- note", "comment.documentation"),
        ("fn f()\n  let a: int = 1\nend\n", "int", "type.builtin"),
        ("fn f(p: Point)\nend\n", "Point", "type"),
        ("component Bar()\nend\n", "Bar", "tag"),
        ("component Bar()\n  Box {}\nend\n", "Box", "tag"),
        ("component Bar()\n  Box {width = 1}\nend\n", "width", "property"),
        ("fn f()\n  let r = {x = 1}\nend\n", "x", "variable.member"),
        ("fn add()\nend\n", "add", "function"),
        ("fn f()\n  g(1)\nend\n", "g", "function.call"),
        ("fn f()\n  let t = true\nend\n", "true", "boolean"),
        // The code of an interpolation is code: `count` and `1` are not text of the string.
        ("fn f()\n  let label = \"a {count + 1} b\"\nend\n", "a ", "string"),
        ("fn f()\n  let label = \"a {count + 1} b\"\nend\n", "count", "variable"),
        ("fn f()\n  let label = \"a {count + 1} b\"\nend\n", "1", "number"),
    ];
    for (text, token, expected) in cases {
        let capture = highlight_of(&scratch, text, token);
        assert_eq!(capture, *expected, "`{token}` in {text:?} is highlighted as `{capture}`, not `{expected}`");
    }
}

/// The words between `reserved:` and the end of its list in grammar.js.
fn reserved_words(grammar: &str) -> Vec<String> {
    let start = grammar.find("reserved:").expect("grammar.js has a reserved list");
    let rest = &grammar[start..];
    let end = rest.find("],").expect("the reserved list ends");
    rest[..end].split('\'').skip(1).step_by(2).map(String::from).collect()
}

/// A sample in which the keyword is written as a keyword.
fn keyword_sample(keyword: &str) -> &'static str {
    match keyword {
        "let" => "fn f()\n  let x = 1\nend\n",
        "var" => "fn f()\n  var x = 1\nend\n",
        "fn" => "fn f()\nend\n",
        "return" => "fn f()\n  return 1\nend\n",
        "if" => "fn f()\n  if true then\n  end\nend\n",
        "then" => "fn f()\n  if true then\n  end\nend\n",
        "elseif" => "fn f()\n  if a then\n  elseif b then\n  end\nend\n",
        "else" => "fn f()\n  if a then\n  else\n  end\nend\n",
        "end" => "fn f()\nend\n",
        "while" => "fn f()\n  while a do\n  end\nend\n",
        "for" => "fn f()\n  for x in xs do\n  end\nend\n",
        "in" => "fn f()\n  for x in xs do\n  end\nend\n",
        "do" => "fn f()\n  for x in xs do\n  end\nend\n",
        "break" => "fn f()\n  while a do\n    break\n  end\nend\n",
        "continue" => "fn f()\n  while a do\n    continue\n  end\nend\n",
        "match" => "fn f()\n  match a\n    _ => 1\n  end\nend\n",
        "with" => "fn f()\n  let b = {a with x = 1}\nend\n",
        "type" => "type A = int\n",
        "enum" => "enum E\n  X\nend\n",
        "pub" => "pub fn f()\nend\n",
        "local" => "local fn f()\nend\n",
        "import" => "import \"x\"\n",
        "as" => "import \"x\" as y\n",
        "and" => "fn f()\n  let a = b and c\nend\n",
        "or" => "fn f()\n  let a = b or c\nend\n",
        "not" => "fn f()\n  let a = not b\nend\n",
        "true" => "fn f()\n  let a = true\nend\n",
        "false" => "fn f()\n  let a = false\nend\n",
        "try" => "fn f()\n  let a = try g()\nend\n",
        "test" => "test \"t\"\nend\n",
        "where" => "fn f(x: a): a where show a\nend\n",
        "component" => "component C()\nend\n",
        "state" => "component C()\n  state x = 1\nend\n",
        "derived" => "component C()\n  derived x = 1\nend\n",
        "key" => "component C()\n  Column {\n    for x in xs key x do\n      Row {}\n    end\n  }\nend\n",
        other => panic!("no sample for the keyword `{other}`: add one to keyword_sample"),
    }
}

#[test]
fn keywords_are_known() {
    let grammar = fs::read_to_string(grammar_dir().join("grammar.js")).expect("grammar.js can be read");
    let reserved = reserved_words(&grammar);
    let scratch = Scratch::new("keywords");
    for keyword in KEYWORDS {
        assert!(
            reserved.iter().any(|r| r == keyword),
            "`{keyword}` is in kachel_syntax::KEYWORDS but not in the reserved list of grammar.js"
        );
        let sample = keyword_sample(keyword);
        let capture = highlight_of(&scratch, sample, keyword);
        assert!(
            capture.starts_with("keyword") || capture == "boolean",
            "`{keyword}` is highlighted as `{capture}`, not as a keyword, in {sample:?}"
        );
    }
}
