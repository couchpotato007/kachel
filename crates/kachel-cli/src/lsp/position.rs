//! Positions. Ours (`Pos`) are 1-based in lines and count Unicode scalar values in columns; LSP counts 0-based lines
//! and UTF-16 units. A `Pos` past the end of its line or text is the end of that line or text.

use kachel_diag::{Pos, Span};
use serde_json::{json, Value};

/// The byte offset where the 1-based line `line` starts (the end of the text for a line past the last one).
fn line_start(text: &str, line: usize) -> usize {
    let mut start = 0;
    for _ in 1..line {
        match text[start..].find('\n') {
            Some(i) => start += i + 1,
            None => return text.len(),
        }
    }
    start
}

/// The byte offset of `pos` in `text`.
pub fn byte_of(text: &str, pos: Pos) -> usize {
    let start = line_start(text, pos.line.max(1));
    let end = text[start..].find('\n').map_or(text.len(), |i| start + i);
    let mut offset = start;
    for (n, c) in text[start..end].chars().enumerate() {
        if n + 1 >= pos.col {
            break;
        }
        offset += c.len_utf8();
    }
    offset
}

/// The LSP position (0-based line, UTF-16 column) of a byte offset of `text`.
pub fn lsp_of(text: &str, byte: usize) -> (usize, usize) {
    let before = &text[..byte];
    let line = before.matches('\n').count();
    let start = before.rfind('\n').map_or(0, |i| i + 1);
    (line, before[start..].encode_utf16().count())
}

/// The LSP `Position` of one of our positions in `text`.
pub fn lsp_pos(text: &str, pos: Pos) -> Value {
    let (line, character) = lsp_of(text, byte_of(text, pos));
    json!({"line": line, "character": character})
}

/// The LSP `Range` of one of our spans in `text`.
pub fn range(text: &str, span: Span) -> Value {
    json!({"start": lsp_pos(text, span.start), "end": lsp_pos(text, span.end)})
}

/// The `(line, character)` pairs of an LSP range, start and end.
pub fn bounds(range: &Value) -> Option<((u64, u64), (u64, u64))> {
    let at = |pos: &Value| Some((pos["line"].as_u64()?, pos["character"].as_u64()?));
    Some((at(&range["start"])?, at(&range["end"])?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_count_utf16_units_after_non_ascii() {
        // `ä` is one unit, the emoji two: the `x` is at unit 5 (0-based) of line 2.
        let text = "first\nä😀x\n";
        let x = Pos { line: 2, col: 3 };
        assert_eq!(lsp_of(text, byte_of(text, x)), (1, 3));
        assert_eq!(byte_of(text, x), "first\nä😀".len());
    }

    #[test]
    fn past_the_end_is_the_end_of_the_line() {
        let text = "ab\ncd";
        assert_eq!(byte_of(text, Pos { line: 1, col: 99 }), 2);
        assert_eq!(byte_of(text, Pos { line: 9, col: 1 }), text.len());
    }
}
