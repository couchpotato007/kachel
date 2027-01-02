//! The `expect` file of a golden case (ADR 0080): targeted expectations on JSON outputs instead of whole snapshots.

use serde_json::Value;

/// One line of an `expect` file: `TARGET SELECTOR PATH = JSON`.
#[derive(Debug, Clone, PartialEq)]
pub struct Expectation {
    /// The 1-based line number in the file, for messages.
    pub line: usize,
    pub target: Target,
    /// `Some(id)` for `#id`, `None` for `.` (the document's root).
    pub node: Option<String>,
    pub path: Vec<Seg>,
    /// `None` for the word `absent`: the path leads nowhere (`#id paint_run = absent`), or no node has the id (`#id . = absent`).
    pub value: Option<Value>,
    /// The line as written, for messages.
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    File(String),
    Stdout,
    /// `step:NAME`, the step that the `steps` file names.
    Step(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Seg {
    Key(String),
    Index(usize),
}

/// Parses the lines of an `expect` file. Empty lines and comments (a first non-space `#`) are skipped.
pub fn parse(text: &str) -> Result<Vec<Expectation>, String> {
    let mut out = Vec::new();
    for (at, raw) in text.lines().enumerate() {
        let line = at + 1;
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let (left, value_text) = trimmed.split_once(" = ").ok_or_else(|| format!("expect line {line}: no ` = `"))?;
        let words: Vec<&str> = left.split_whitespace().collect();
        let [target, selector, path] = words[..] else {
            return Err(format!("expect line {line}: want TARGET SELECTOR PATH = JSON"));
        };
        let target = parse_target(target, line)?;
        let node = match selector {
            "." => None,
            _ => match selector.strip_prefix('#') {
                Some(id) if !id.is_empty() => Some(id.to_string()),
                _ => return Err(format!("expect line {line}: the selector is `.` or `#ID`, not `{selector}`")),
            },
        };
        let path = parse_path(path, line)?;
        let value = match value_text.trim() {
            "absent" => None,
            json => Some(
                serde_json::from_str(json).map_err(|e| format!("expect line {line}: the value is not JSON: {e}"))?,
            ),
        };
        out.push(Expectation { line, target, node, path, value, text: trimmed.to_string() });
    }
    Ok(out)
}

/// Whether `word` can name a step: letters, digits, `_` and `-`, the first one a letter.
pub fn is_step_name(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_alphabetic())
        && word.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

fn parse_target(word: &str, line: usize) -> Result<Target, String> {
    if word == "stdout" {
        return Ok(Target::Stdout);
    }
    if let Some(name) = word.strip_prefix("step:") {
        if is_step_name(name) {
            return Ok(Target::Step(name.to_string()));
        }
        return Err(format!("expect line {line}: `{word}` names no step (`step:NAME`, the name starts with a letter)"));
    }
    Ok(Target::File(word.to_string()))
}

/// `a.b[0][1].c`: each part is a key, optionally followed by one or more `[n]`. In a document that is an array the path begins
/// with its `[n]`.
fn parse_path(text: &str, line: usize) -> Result<Vec<Seg>, String> {
    let bad = || format!("expect line {line}: bad path `{text}`");
    let mut out = Vec::new();
    // The node itself, for `#id . = absent`.
    if text == "." {
        return Ok(out);
    }
    for (at, part) in text.split('.').enumerate() {
        let key_end = part.find('[').unwrap_or(part.len());
        let key = &part[..key_end];
        if !key.is_empty() {
            out.push(Seg::Key(key.to_string()));
        } else if at > 0 || part.is_empty() {
            return Err(bad());
        }
        let mut rest = &part[key_end..];
        while !rest.is_empty() {
            let inner = rest.strip_prefix('[').ok_or_else(bad)?;
            let close = inner.find(']').ok_or_else(bad)?;
            let index = inner[..close].parse::<usize>().map_err(|_| bad())?;
            out.push(Seg::Index(index));
            rest = &inner[close + 1..];
        }
    }
    Ok(out)
}

/// The node of `doc` whose `id` is `id`: exactly one object anywhere in the document. The `props` of a node are no node: a
/// component that hands its prop `id` to its element has the id there too.
pub fn find_node<'a>(doc: &'a Value, id: &str) -> Result<&'a Value, String> {
    fn collect<'a>(value: &'a Value, id: &str, found: &mut Vec<&'a Value>) {
        match value {
            Value::Object(map) => {
                if map.get("id").and_then(Value::as_str) == Some(id) {
                    found.push(value);
                }
                map.iter().filter(|(key, _)| *key != "props").for_each(|(_, child)| collect(child, id, found));
            }
            Value::Array(items) => items.iter().for_each(|child| collect(child, id, found)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    collect(doc, id, &mut found);
    match found.len() {
        1 => Ok(found[0]),
        0 => Err(format!("no node with id `{id}`")),
        n => Err(format!("{n} nodes with id `{id}`")),
    }
}

/// The value at `path` below `node`, following keys of objects and indices of arrays.
pub fn at_path<'a>(node: &'a Value, path: &[Seg]) -> Result<&'a Value, String> {
    let mut current = node;
    for (at, seg) in path.iter().enumerate() {
        let next = match seg {
            Seg::Key(key) => current.as_object().and_then(|map| map.get(key)),
            Seg::Index(index) => current.as_array().and_then(|items| items.get(*index)),
        };
        current = next.ok_or_else(|| format!("no `{}`", path_text(&path[..=at])))?;
    }
    Ok(current)
}

/// `a.b[0].c`, for messages.
fn path_text(path: &[Seg]) -> String {
    let mut out = String::new();
    for (at, seg) in path.iter().enumerate() {
        match seg {
            Seg::Key(key) => {
                if at > 0 {
                    out.push('.');
                }
                out.push_str(key);
            }
            Seg::Index(index) => out.push_str(&format!("[{index}]")),
        }
    }
    out
}

/// Equal JSON values: numbers within 0.01, arrays and objects element by element, everything else exactly.
pub fn same(expected: &Value, actual: &Value) -> bool {
    if let (Some(x), Some(y)) = (expected.as_f64(), actual.as_f64()) {
        return (x - y).abs() <= 0.01;
    }
    match (expected, actual) {
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same(x, y)),
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len() && a.iter().all(|(key, x)| b.get(key).is_some_and(|y| same(x, y)))
        }
        _ => expected == actual,
    }
}

/// Checks one expectation against the document it names. The error is the line for the failure report.
pub fn check(e: &Expectation, doc: &Value) -> Result<(), String> {
    let found = || -> Result<(), String> {
        let node = match &e.node {
            None => Ok(doc),
            Some(id) => find_node(doc, id),
        };
        let Some(value) = &e.value else {
            // A path is absent only on a node that is there: a wrong id must not pass. `.` asks for the node itself.
            return match (node, e.path.is_empty()) {
                (Err(reason), true) if reason.starts_with("no node") => Ok(()),
                (node, _) => match at_path(node?, &e.path) {
                    Ok(actual) => Err(format!("expected nothing, got {actual}")),
                    Err(_) => Ok(()),
                },
            };
        };
        let actual = at_path(node?, &e.path)?;
        if same(value, actual) {
            Ok(())
        } else {
            Err(format!("expected {value}, got {actual}"))
        }
    };
    found().map_err(|reason| format!("  expect line {}: `{}`: {}", e.line, e.text, reason))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_a_full_line() {
        let parsed = parse("step:half #moved painted.x = 164\n").unwrap();
        assert_eq!(parsed.len(), 1);
        let e = &parsed[0];
        assert_eq!(e.line, 1);
        assert_eq!(e.target, Target::Step("half".into()));
        assert_eq!(e.node.as_deref(), Some("moved"));
        assert_eq!(e.path, vec![Seg::Key("painted".into()), Seg::Key("x".into())]);
        assert_eq!(e.value, Some(json!(164)));
        assert_eq!(e.text, "step:half #moved painted.x = 164");
    }

    #[test]
    fn the_prop_of_a_component_is_no_node() {
        let tree = json!({"props": {"id": "a", "on": true}, "children": [{"id": "a", "bounds": 1}]});
        assert_eq!(find_node(&tree, "a").unwrap()["bounds"], json!(1));
    }

    #[test]
    fn a_path_into_an_array_document_begins_with_an_index() {
        let parsed = parse("step:log . [1].a[0] = 2\n").unwrap();
        assert_eq!(parsed[0].path, vec![Seg::Index(1), Seg::Key("a".into()), Seg::Index(0)]);
        assert_eq!(at_path(&json!([0, {"a": [2]}]), &parsed[0].path), Ok(&json!(2)));
        assert!(parse("step:log . a.[1] = 2\n").is_err());
    }

    #[test]
    fn skips_comments_and_empty_lines_and_keeps_line_numbers() {
        let parsed = parse("# a comment\n\nout.json . a = 1\n").unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].line, 3);
        assert_eq!(parsed[0].target, Target::File("out.json".into()));
        assert_eq!(parsed[0].node, None);
    }

    #[test]
    fn a_line_without_equals_or_with_two_words_is_an_error_naming_the_line() {
        let no_equals = parse("# c\nout.json . a 1\n").unwrap_err();
        assert!(no_equals.contains("expect line 2"), "{no_equals}");
        let two_words = parse("out.json . = 1\n").unwrap_err();
        assert!(two_words.contains("expect line 1"), "{two_words}");
    }

    #[test]
    fn targets_stdout_and_steps() {
        assert_eq!(parse("stdout . a = 1").unwrap()[0].target, Target::Stdout);
        // A step is addressed by its name only (ADR 0080): a number would move with every step added before it.
        assert!(parse("step:5 . a = 1").unwrap_err().contains("`step:5` names no step"));
        assert_eq!(parse("step:half-way . a = 1").unwrap()[0].target, Target::Step("half-way".into()));
        assert!(parse("step:2nd . a = 1").is_err());
    }

    #[test]
    fn parses_indices_in_a_path() {
        let parsed = parse("out.json #n children[0][1].id = \"x\"").unwrap();
        assert_eq!(
            parsed[0].path,
            vec![Seg::Key("children".into()), Seg::Index(0), Seg::Index(1), Seg::Key("id".into()),]
        );
    }

    #[test]
    fn find_node_searches_the_whole_document() {
        let doc = json!({"children": [{"id": "a", "children": [{"id": "b", "bounds": {"x": 1}}]}]});
        assert_eq!(find_node(&doc, "b").unwrap(), &json!({"id": "b", "bounds": {"x": 1}}));
        assert!(find_node(&doc, "z").unwrap_err().contains("no node with id `z`"));
        let twice = json!({"children": [{"id": "a"}, {"id": "a"}]});
        assert!(find_node(&twice, "a").unwrap_err().contains("2 nodes with id `a`"));
    }

    #[test]
    fn at_path_names_the_missing_segment() {
        let doc = json!({"computed": {"padding": [1, 2, 3]}});
        assert_eq!(
            at_path(&doc, &[Seg::Key("computed".into()), Seg::Key("padding".into()), Seg::Index(2)]).unwrap(),
            &json!(3)
        );
        let err = at_path(&doc, &[Seg::Key("computed".into()), Seg::Key("padding".into()), Seg::Index(3)]).unwrap_err();
        assert_eq!(err, "no `computed.padding[3]`");
    }

    #[test]
    fn same_compares_numbers_within_a_hundredth_and_containers_whole() {
        assert!(same(&json!(280), &json!(280.004)));
        assert!(!same(&json!(280), &json!(280.02)));
        assert!(!same(&json!({"x": 1, "y": 2}), &json!({"x": 1})));
        assert!(!same(&json!([1, 2]), &json!([1, 2, 3])));
        assert!(same(&json!({"x": 1, "y": [2]}), &json!({"y": [2.001], "x": 1})));
    }

    #[test]
    fn absent_wants_no_value_at_the_path_or_no_node_with_the_id() {
        let doc = json!({"id": "a", "bounds": {"x": 1}});
        let run = |line: &str| check(&parse(line).unwrap()[0], &doc);
        assert!(run("out.json #a paint_run = absent").is_ok());
        assert!(run("out.json #b . = absent").is_ok());
        assert!(run("out.json #a bounds = absent").unwrap_err().contains("expected nothing, got"));
        assert!(run("out.json #a . = absent").unwrap_err().contains("expected nothing, got"));
        // A path below a node that is not there is a mistake in the case, not an absence.
        assert!(run("out.json #b bounds = absent").unwrap_err().contains("no node with id `b`"));
    }

    #[test]
    fn check_reports_the_expected_and_the_actual_value_with_the_line() {
        let doc = json!({"id": "moved", "bounds": {"x": 12}});
        let e = &parse("out.json #moved bounds.x = 10").unwrap()[0];
        let message = check(e, &doc).unwrap_err();
        assert!(message.contains("expected 10, got 12"), "{message}");
        assert!(message.contains("out.json #moved bounds.x = 10"), "{message}");
        assert!(check(&parse("out.json #moved bounds.x = 12").unwrap()[0], &doc).is_ok());
    }
}
