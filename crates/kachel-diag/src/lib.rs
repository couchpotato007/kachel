//! Diagnostics: the shared error type, its code registry, and its JSON and text renderings.

use serde::Serialize;
use std::ops::Range;

/// A position in a source file. `line` and `col` are 1-based; `col` counts Unicode scalar values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

/// A span in a source file. `end` is exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Span {
    pub start: Pos,
    pub end: Pos,
}

/// The position of a byte offset in `source`.
pub fn pos_at(source: &str, byte_offset: usize) -> Pos {
    let before = &source[..byte_offset];
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    let line = before.matches('\n').count() + 1;
    let col = source[line_start..byte_offset].chars().count() + 1;
    Pos { line, col }
}

/// The span of a byte range in `source`.
pub fn span_of(source: &str, byte_range: Range<usize>) -> Span {
    Span {
        start: pos_at(source, byte_range.start),
        end: pos_at(source, byte_range.end),
    }
}

#[cfg(test)]
mod span_tests {
    use super::*;

    #[test]
    fn columns_count_scalar_values_on_the_first_line() {
        // "ä" is 2 bytes and "😀" is 4 bytes, but each is one column.
        let source = "ä😀x";
        // "ä" takes bytes 0..2 and "😀" bytes 2..6, so 'x' is at bytes 6..7.
        assert_eq!(
            span_of(source, 6..7),
            Span {
                start: Pos { line: 1, col: 3 },
                end: Pos { line: 1, col: 4 },
            }
        );
    }

    #[test]
    fn lines_and_columns_after_a_non_ascii_line() {
        // Line 1 is "ä😀x" plus a newline (8 bytes). On line 2, "é" starts at byte 9 (after "y").
        let source = "ä😀x\nyé";
        assert_eq!(
            span_of(source, 9..11),
            Span {
                start: Pos { line: 2, col: 2 },
                end: Pos { line: 2, col: 3 },
            }
        );
    }

    #[test]
    fn empty_source_has_span_one_one_to_one_one() {
        assert_eq!(
            span_of("", 0..0),
            Span {
                start: Pos { line: 1, col: 1 },
                end: Pos { line: 1, col: 1 },
            }
        );
    }
}
