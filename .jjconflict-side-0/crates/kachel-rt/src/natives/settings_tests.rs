//! The helpers of `kachel/settings` (ADR 0121, #340): the merge of a file over the defaults, and the write that changes only
//! what the program changed. The expected texts are written by hand.

use super::settings::{merge, write};

#[test]
fn a_merge_adds_the_defaults_a_file_does_not_have() {
    assert_eq!(merge(r#"{"a": 2}"#, r#"{"a": 1, "b": 1}"#), r#"{"a":2,"b":1}"#);
    assert_eq!(merge("{}", r#"{"a": 1}"#), r#"{"a":1}"#);
}

#[test]
fn a_merge_keeps_unknown_fields_and_null() {
    assert_eq!(merge(r#"{"x": [1], "a": null}"#, r#"{"a": 1}"#), r#"{"a":null,"x":[1]}"#);
}

#[test]
fn a_text_that_is_no_object_comes_back_as_it_is() {
    assert_eq!(merge("[1]", r#"{"a": 1}"#), "[1]");
    assert_eq!(merge("{", r#"{"a": 1}"#), "{");
    assert_eq!(merge("", r#"{"a": 1}"#), "");
}

/// The rows of the table: the file, the encoded values before and next, the defaults, and the text of the write.
#[test]
fn the_write_table() {
    let cases: &[(&str, &str, &str, &str, &str, &str)] = &[
        (
            "a changed field is written, the others stay",
            r#"{}"#,
            r#"{"a":1,"b":1}"#,
            r#"{"a":2,"b":1}"#,
            r#"{"a":1,"b":1}"#,
            "{\n  \"a\": 2\n}\n",
        ),
        (
            "an unknown field survives at the top level",
            r#"{"x": [1, 2], "a": 1}"#,
            r#"{"a":1}"#,
            r#"{"a":3}"#,
            r#"{"a":1}"#,
            "{\n  \"x\": [1, 2],\n  \"a\": 3\n}\n",
        ),
        (
            "an unknown field survives in a nested record, and a changed nested field is written",
            r#"{"n": {"k": 1, "z": 2}}"#,
            r#"{"n":{"k":1}}"#,
            r#"{"n":{"k":5}}"#,
            r#"{"n":{"k":1}}"#,
            "{\n  \"n\": {\"k\": 5, \"z\": 2}\n}\n",
        ),
        (
            "a map key that the next value no longer has goes",
            r#"{"m": {"a": 1, "b": 2}}"#,
            r#"{"m":{"a":1,"b":2}}"#,
            r#"{"m":{"a":1}}"#,
            r#"{"m":{"a":1,"b":2}}"#,
            "{\n  \"m\": {\"a\": 1}\n}\n",
        ),
        (
            "an enum whose word changes is written as the new word",
            r#"{"e": "x"}"#,
            r#"{"e":"x"}"#,
            r#"{"e":"y"}"#,
            r#"{"e":"x"}"#,
            "{\n  \"e\": \"y\"\n}\n",
        ),
        (
            "an array is replaced whole",
            r#"{"arr": [1, 2]}"#,
            r#"{"arr":[1,2]}"#,
            r#"{"arr":[1,3]}"#,
            r#"{"arr":[]}"#,
            "{\n  \"arr\": [1,3]\n}\n",
        ),
        (
            "a field changed back to its default is left out",
            r#"{"a": 2}"#,
            r#"{"a":2}"#,
            r#"{"a":1}"#,
            r#"{"a":1}"#,
            "{}\n",
        ),
        (
            "the order of the file stays, and a changed field keeps its place",
            r#"{"b": 2, "a": 1}"#,
            r#"{"a":1,"b":2}"#,
            r#"{"a":5,"b":2}"#,
            r#"{"a":1,"b":2}"#,
            "{\n  \"b\": 2,\n  \"a\": 5\n}\n",
        ),
        (
            "a new field comes last, in the order of the next value",
            r#"{"a": 1}"#,
            r#"{"a":1}"#,
            r#"{"a":1,"c":3}"#,
            r#"{"a":1,"c":0}"#,
            "{\n  \"a\": 1,\n  \"c\": 3\n}\n",
        ),
        (
            "a big number and 1.0 keep their exact text",
            r#"{"n": 12345678901234567890123, "a": 1.0}"#,
            r#"{"a":1.0}"#,
            r#"{"a":2.0}"#,
            r#"{"a":1.0}"#,
            "{\n  \"n\": 12345678901234567890123,\n  \"a\": 2.0\n}\n",
        ),
        (
            "a duplicate key that changes is written once",
            r#"{"a": 1, "a": 4}"#,
            r#"{"a":4}"#,
            r#"{"a":5}"#,
            r#"{"a":1}"#,
            "{\n  \"a\": 5\n}\n",
        ),
        (
            "an edit by hand that the watch has not told yet survives",
            r#"{"a": 7}"#,
            r#"{"a":1}"#,
            r#"{"a":1,"b":2}"#,
            r#"{"a":1,"b":0}"#,
            "{\n  \"a\": 7,\n  \"b\": 2\n}\n",
        ),
        (
            "a null that is not changed stays",
            r#"{"a": null}"#,
            r#"{"a":1}"#,
            r#"{"a":1}"#,
            r#"{"a":1}"#,
            "{\n  \"a\": null\n}\n",
        ),
        (
            "the default again, with nothing in the file, writes an empty object",
            "{}",
            r#"{"a":1}"#,
            r#"{"a":1}"#,
            r#"{"a":1}"#,
            "{}\n",
        ),
        ("a text that is no object gives no text", "[1]", r#"{"a":1}"#, r#"{"a":2}"#, r#"{"a":1}"#, ""),
        ("an empty text gives no text", "", r#"{"a":1}"#, r#"{"a":2}"#, r#"{"a":1}"#, ""),
    ];
    for (name, file, before, next, defaults, expected) in cases {
        assert_eq!(write(file, before, next, defaults), *expected, "{name}");
    }
}
