//! The natives of `kachel/settings` (ADR 0121, point 6, #340): the text of a settings file over its defaults, and the text of
//! a write that changes only what the program changed. Both are text to text, so the interpreter and the JIT share them; the
//! package decodes and checks the texts (`kachel_std::SettingsOp`).

use std::fmt;

use kachel_std::SettingsOp;
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;
use serde_json::{Map, Value as Json};

use crate::heap::str_new;
use crate::{NativeFn, RtCtx, OK};

/// The native of a `kachel/settings` operation.
pub fn settings_fn(op: SettingsOp) -> NativeFn {
    match op {
        SettingsOp::Merge => merge_native,
        SettingsOp::Write => write_native,
    }
}

/// The text of the string object `p`.
///
/// # Safety
/// `p` is a live string object of the arguments, which the native borrows.
unsafe fn text<'a>(p: u64) -> &'a str {
    crate::heap::str_get(p)
}

/// `fn(string, string) -> string`: the text of the file over the defaults.
unsafe extern "C" fn merge_native(
    _ctx: *mut RtCtx,
    _tys: *const &'static crate::typeinfo::TypeInfo,
    args: *const u64,
    ret: *mut u64,
) -> u32 {
    *ret = str_new(&merge(text(*args), text(*args.add(1))));
    OK
}

/// `fn(string, string, string, string) -> string`: the text of the file after the change from `before` to `next`.
unsafe extern "C" fn write_native(
    _ctx: *mut RtCtx,
    _tys: *const &'static crate::typeinfo::TypeInfo,
    args: *const u64,
    ret: *mut u64,
) -> u32 {
    let text_of = write(text(*args), text(*args.add(1)), text(*args.add(2)), text(*args.add(3)));
    *ret = str_new(&text_of);
    OK
}

/// The text of the file over the defaults (both objects): each top-level field of the file replaces the default of its name,
/// the other defaults stay, and unknown fields of the file stay too. A text that is no JSON object comes back as it is, so that
/// the decode reports it.
pub fn merge(file: &str, defaults: &str) -> String {
    let (Ok(Json::Object(file)), Ok(Json::Object(mut merged))) =
        (serde_json::from_str::<Json>(file), serde_json::from_str::<Json>(defaults))
    else {
        return file.to_string();
    };
    for (key, value) in file {
        merged.insert(key, value);
    }
    to_text(&Json::Object(merged))
}

/// The text of the file after a change from `before` to `next` (encoded values), with the defaults for the top level. Per key,
/// where the file and the values agree on an object, the change goes into it:
/// - a key that `before` does not have is unknown, and stays as the file has it;
/// - a key whose value is equal in `before` and `next` stays as the file has it (or stays absent);
/// - a key that `next` no longer has goes;
/// - else the value of `next` is written, unless it is the default of a top-level field, which then goes.
///
/// New keys come last, in the order of `next`. The text of a kept value is its own text; one top-level field per line. "" when
/// the file is not a JSON object.
pub fn write(file: &str, before: &str, next: &str, defaults: &str) -> String {
    let (Some(file), Ok(Json::Object(before)), Ok(Json::Object(next)), Ok(Json::Object(defaults))) = (
        file_entries(file),
        serde_json::from_str::<Json>(before),
        serde_json::from_str::<Json>(next),
        serde_json::from_str::<Json>(defaults),
    ) else {
        return String::new();
    };
    let entries = edit(file, &before, &next, Some(&defaults));
    if entries.is_empty() {
        return "{}\n".to_string();
    }
    let lines: Vec<String> = entries.iter().map(|(key, value)| format!("  {}: {value}", key_text(key))).collect();
    format!("{{\n{}\n}}\n", lines.join(",\n"))
}

/// The entries of one object: each key with the text of its value as the file has it.
fn edit(
    file: Vec<(String, String)>,
    before: &Map<String, Json>,
    next: &Map<String, Json>,
    defaults: Option<&Map<String, Json>>,
) -> Vec<(String, String)> {
    let is_default = |key: &str, value: &Json| defaults.is_some_and(|d| d.get(key) == Some(value));
    let mut out: Vec<(String, String)> = Vec::new();
    let mut written: Vec<String> = Vec::new();
    for (key, raw) in &file {
        match before.get(key) {
            // Unknown to the program: it stays.
            None => out.push((key.clone(), raw.clone())),
            // The program no longer has it: it goes.
            Some(_) if !next.contains_key(key) => {}
            Some(old) if old == &next[key] => out.push((key.clone(), raw.clone())),
            Some(old) => {
                // A key that appears twice in the file is written once, at its first place.
                if written.contains(key) {
                    continue;
                }
                written.push(key.clone());
                let new = &next[key];
                if is_default(key, new) {
                    continue;
                }
                let value = match (old, new, file_entries(raw)) {
                    (Json::Object(old), Json::Object(new), Some(inner)) => to_object(edit(inner, old, new, None)),
                    _ => to_text(new),
                };
                out.push((key.clone(), value));
            }
        }
    }
    for (key, value) in next {
        if file.iter().any(|(k, _)| k == key) || before.get(key) == Some(value) || is_default(key, value) {
            continue;
        }
        out.push((key.clone(), to_text(value)));
    }
    out
}

/// The entries of a JSON object with the text of each value, or `None` when the text is no object.
fn file_entries(text: &str) -> Option<Vec<(String, String)>> {
    let Entries(entries) = serde_json::from_str::<Entries>(text).ok()?;
    Some(entries.into_iter().map(|(key, value)| (key, value.get().to_string())).collect())
}

/// An object of a file: its keys with the raw text of each value, in the order of the file.
struct Entries(Vec<(String, Box<RawValue>)>);

impl<'de> Deserialize<'de> for Entries {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Object;
        impl<'de> Visitor<'de> for Object {
            type Value = Entries;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Entries, A::Error> {
                let mut entries = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, Box<RawValue>>()? {
                    entries.push((key, value));
                }
                Ok(Entries(entries))
            }
        }
        deserializer.deserialize_map(Object)
    }
}

/// The text of an object of entries, on one line.
fn to_object(entries: Vec<(String, String)>) -> String {
    let parts: Vec<String> = entries.iter().map(|(key, value)| format!("{}: {value}", key_text(key))).collect();
    format!("{{{}}}", parts.join(", "))
}

fn key_text(key: &str) -> String {
    to_text(&Json::String(key.to_string()))
}

fn to_text(value: &Json) -> String {
    serde_json::to_string(value).expect("a JSON value always prints")
}
