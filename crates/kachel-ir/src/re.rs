//! `std/re` at run time (M2 ticket #23, ADR 0021). The `regex` crate compiles and matches; the results are
//! Kachel values. Indexes are not offered, so no byte offsets leave this module.

use crate::interp::{Key, Value};
use crate::Program;
use indexmap::IndexMap;
use kachel_std::ReOp;
use std::rc::Rc;

/// The size limit of a compiled pattern in bytes (ADR 0021). A larger pattern is an `Err`, not a panic.
const SIZE_LIMIT: usize = 1 << 20;

/// A compiled pattern: its source text (shown, and compared for equality) and the matcher.
#[derive(Debug, Clone)]
pub struct Compiled {
    pub pattern: Rc<str>,
    pub regex: regex::Regex,
}

impl PartialEq for Compiled {
    fn eq(&self, other: &Self) -> bool {
        self.pattern == other.pattern
    }
}

/// Runs an operation of `std/re`. Sema checks the argument kinds, so a mismatch is a bug here.
pub fn run(program: &Program, op: ReOp, args: Vec<Value>) -> Value {
    if op != ReOp::Compile {
        return matches_op(program, op, args);
    }
    let Value::Str(pattern) = &args[0] else {
        unreachable!("sema checks that compile takes a string")
    };
    match regex::RegexBuilder::new(pattern).size_limit(SIZE_LIMIT).build() {
        Ok(regex) => result(program, true, Value::Regex(Rc::new(Compiled { pattern: pattern.clone(), regex }))),
        Err(e) => result(program, false, text(&one_line(&e.to_string()))),
    }
}

/// The operations that take a compiled pattern and a string.
fn matches_op(program: &Program, op: ReOp, args: Vec<Value>) -> Value {
    let Value::Regex(re) = &args[0] else {
        unreachable!("sema checks that the first argument is a Regex")
    };
    let Value::Str(s) = &args[1] else {
        unreachable!("sema checks that the subject is a string")
    };
    let s: &str = s;
    let re = &re.regex;
    match op {
        ReOp::IsMatch => Value::Bool(re.is_match(s)),
        ReOp::Find => option(program, re.find(s).map(|m| text(m.as_str()))),
        ReOp::FindAll => array(re.find_iter(s).map(|m| text(m.as_str())).collect()),
        ReOp::Captures => option(
            program,
            re.captures(s).map(|caps| {
                array(caps.iter().map(|g| option(program, g.map(|m| text(m.as_str())))).collect())
            }),
        ),
        ReOp::Named => option(
            program,
            re.captures(s).map(|caps| {
                let mut map = IndexMap::new();
                for name in re.capture_names().flatten() {
                    if let Some(m) = caps.name(name) {
                        map.insert(Key(text(name)), text(m.as_str()));
                    }
                }
                Value::Map(Rc::new(map))
            }),
        ),
        ReOp::Replace => {
            let Value::Str(with) = &args[2] else {
                unreachable!("sema checks that the replacement is a string")
            };
            text(&re.replace_all(s, &**with))
        }
        ReOp::Split => array(re.split(s).map(text).collect()),
        ReOp::Compile => unreachable!("compile takes a string, not a regex"),
    }
}

fn text(s: &str) -> Value {
    Value::Str(s.into())
}

fn array(items: Vec<Value>) -> Value {
    Value::Array(Rc::new(items))
}

/// `Some(v)` or `None` of the prelude's `Option`.
fn option(program: &Program, v: Option<Value>) -> Value {
    let tag = if v.is_some() { "Some" } else { "None" };
    let (enum_id, tag) = crate::json::prelude_variant(program, "Option", tag);
    Value::Variant {
        enum_id,
        tag,
        payload: Rc::from(v.into_iter().collect::<Vec<_>>()),
    }
}

/// `Ok(v)` or `Err(v)` of the prelude's `Result`.
fn result(program: &Program, ok: bool, v: Value) -> Value {
    let tag = if ok { "Ok" } else { "Err" };
    let (enum_id, tag) = crate::json::prelude_variant(program, "Result", tag);
    Value::Variant {
        enum_id,
        tag,
        payload: Rc::from(vec![v]),
    }
}

/// The message of the regex parser on one line. A parse error spans several lines (pattern, caret, `error: ...`);
/// only its `error:` line is kept, as `invalid pattern: ...`. Other messages are trimmed and joined with a space.
fn one_line(message: &str) -> String {
    if let Some(reason) = message.lines().find_map(|l| l.trim().strip_prefix("error:")) {
        return format!("invalid pattern: {}", reason.trim());
    }
    message.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ")
}
