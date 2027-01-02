//! Diagnostics: the shared error type, its code registry, and its JSON and text renderings.

pub mod registry;

use serde::Serialize;
use std::ops::Range;

/// A position in a source file. `line` and `col` are 1-based; `col` counts Unicode scalar values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Hash)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

/// A span in a source file. `end` is exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Hash)]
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

/// The starts of the lines of a text: many positions of one text without a scan from its start for each (ADR 0097).
pub struct Lines<'a> {
    source: &'a str,
    starts: Vec<usize>,
}

impl<'a> Lines<'a> {
    pub fn new(source: &'a str) -> Lines<'a> {
        let starts = std::iter::once(0).chain(source.match_indices('\n').map(|(at, _)| at + 1)).collect();
        Lines { source, starts }
    }

    /// The same as `pos_at` of the text.
    pub fn pos_at(&self, byte_offset: usize) -> Pos {
        let line = self.starts.partition_point(|start| *start <= byte_offset);
        let col = self.source[self.starts[line - 1]..byte_offset].chars().count() + 1;
        Pos { line, col }
    }

    /// The same as `span_of` of the text.
    pub fn span_of(&self, byte_range: Range<usize>) -> Span {
        Span { start: self.pos_at(byte_range.start), end: self.pos_at(byte_range.end) }
    }
}

/// The span of a byte range in `source`.
pub fn span_of(source: &str, byte_range: Range<usize>) -> Span {
    Span { start: pos_at(source, byte_range.start), end: pos_at(source, byte_range.end) }
}

/// Whether a diagnostic stops the build.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

/// A secondary span with a message, shown next to the primary span. `file` is set only when the label
/// is in another file than the diagnostic (a label in the same file leaves it out).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Label {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    pub span: Span,
    pub message: String,
}

/// A single text replacement in a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Edit {
    pub file: String,
    pub span: Span,
    pub text: String,
}

/// A machine-applicable fix: a message and the edits it consists of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Fix {
    pub message: String,
    pub edits: Vec<Edit>,
}

/// One diagnostic. Field order is the order of the JSON output (SPEC 11.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub code: String,
    pub severity: Severity,
    pub message: String,
    pub file: String,
    pub span: Span,
    pub labels: Vec<Label>,
    pub notes: Vec<String>,
    pub fixes: Vec<Fix>,
}

/// The result of a command: all diagnostics and how many files were checked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    pub diagnostics: Vec<Diagnostic>,
    pub files_checked: usize,
}

impl Report {
    /// True if any diagnostic is an error; decides the exit code (0 without errors, 1 otherwise).
    pub fn has_errors(&self) -> bool {
        self.diagnostics.iter().any(|d| d.severity == Severity::Error)
    }
}

/// Renders a report as one line of JSON with `": "` and `", "` separators (no trailing newline).
pub fn report_to_json(report: &Report) -> String {
    to_json_line(report)
}

/// Renders any serializable value as one line of JSON in the same style as `report_to_json`.
pub fn to_json_line<T: Serialize>(value: &T) -> String {
    let mut buf = Vec::new();
    let mut serializer = serde_json::Serializer::with_formatter(&mut buf, SpacedFormatter);
    value.serialize(&mut serializer).expect("serializing to a Vec cannot fail");
    String::from_utf8(buf).expect("serde_json output is UTF-8")
}

/// Compact JSON with a space after `:` and `,`, matching the examples in SPEC 11.1.
struct SpacedFormatter;

impl serde_json::ser::Formatter for SpacedFormatter {
    fn begin_array_value<W: ?Sized + std::io::Write>(&mut self, writer: &mut W, first: bool) -> std::io::Result<()> {
        if first {
            Ok(())
        } else {
            writer.write_all(b", ")
        }
    }

    fn begin_object_key<W: ?Sized + std::io::Write>(&mut self, writer: &mut W, first: bool) -> std::io::Result<()> {
        if first {
            Ok(())
        } else {
            writer.write_all(b", ")
        }
    }

    fn begin_object_value<W: ?Sized + std::io::Write>(&mut self, writer: &mut W) -> std::io::Result<()> {
        writer.write_all(b": ")
    }
}

/// Renders a report for humans: `file:line:col: severity[CODE]: message`, then one indented line
/// per label (`  label at L:C: message`) and per note (`  note: text`). Empty if there are no diagnostics.
pub fn report_to_text(report: &Report) -> String {
    let mut out = String::new();
    for d in &report.diagnostics {
        let severity = match d.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        };
        out.push_str(&format!(
            "{}:{}:{}: {}[{}]: {}\n",
            d.file, d.span.start.line, d.span.start.col, severity, d.code, d.message
        ));
        for label in &d.labels {
            let file = label.file.as_ref().map_or(String::new(), |f| format!("{f}:"));
            out.push_str(&format!(
                "  label at {file}{}:{}: {}\n",
                label.span.start.line, label.span.start.col, label.message
            ));
        }
        for note in &d.notes {
            out.push_str(&format!("  note: {note}\n"));
        }
        for fix in &d.fixes {
            out.push_str(&format!("  fix: {}\n", fix.message));
        }
    }
    out
}

/// Up to `limit` candidates close to `name`, closest first (`similar_names`). Ties keep the order of the candidates.
///
/// A candidate is close when its optimal-string-alignment distance (Damerau-Levenshtein with adjacent swaps) is within
/// two edits and below the length of `name`: a typo's hint (E0306 and the font names of W0018).
pub fn similar_names<'a>(name: &str, candidates: impl IntoIterator<Item = &'a str>, limit: usize) -> Vec<&'a str> {
    let mut close: Vec<(usize, &'a str)> = candidates
        .into_iter()
        .map(|candidate| (osa_distance(name, candidate), candidate))
        .filter(|(distance, _)| *distance <= 2 && *distance < name.chars().count())
        .collect();
    close.sort_by_key(|(distance, _)| *distance);
    close.into_iter().take(limit).map(|(_, candidate)| candidate).collect()
}

/// The optimal-string-alignment distance between two strings, in characters.
fn osa_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for j in 0..=b.len() {
        d[0][j] = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

#[cfg(test)]
mod text_tests {
    use super::*;

    #[test]
    fn diagnostic_with_label_and_note_is_rendered_with_indentation() {
        let report = Report {
            diagnostics: vec![Diagnostic {
                code: "E0001".into(),
                severity: Severity::Error,
                message: "file not found".into(),
                file: "nope.kl".into(),
                span: Span { start: Pos { line: 1, col: 1 }, end: Pos { line: 1, col: 1 } },
                labels: vec![Label {
                    file: None,
                    span: Span { start: Pos { line: 2, col: 5 }, end: Pos { line: 2, col: 9 } },
                    message: "looked here".into(),
                }],
                notes: vec!["check the spelling".into()],
                fixes: vec![],
            }],
            files_checked: 0,
        };
        assert_eq!(
            report_to_text(&report),
            "nope.kl:1:1: error[E0001]: file not found\n  label at 2:5: looked here\n  note: check the spelling\n"
        );
    }

    #[test]
    fn empty_report_renders_nothing() {
        let report = Report { diagnostics: vec![], files_checked: 1 };
        assert_eq!(report_to_text(&report), "");
    }
}

#[cfg(test)]
mod json_tests {
    use super::*;

    fn span(sl: usize, sc: usize, el: usize, ec: usize) -> Span {
        Span { start: Pos { line: sl, col: sc }, end: Pos { line: el, col: ec } }
    }

    #[test]
    fn empty_report_is_one_spaced_line() {
        let report = Report { diagnostics: vec![], files_checked: 1 };
        assert_eq!(report_to_json(&report), r#"{"diagnostics": [], "files_checked": 1}"#);
    }

    #[test]
    fn diagnostic_matches_spec_section_11_1_shape() {
        let report = Report {
            diagnostics: vec![Diagnostic {
                code: "E0301".into(),
                severity: Severity::Error,
                message: "expected float, found int".into(),
                file: "bar.kl".into(),
                span: span(3, 14, 3, 15),
                labels: vec![Label {
                    file: None,
                    span: span(3, 14, 3, 15),
                    message: "float expected because of this annotation".into(),
                }],
                notes: vec!["int and float are never converted implicitly".into()],
                fixes: vec![Fix {
                    message: "write 1.0".into(),
                    edits: vec![Edit { file: "bar.kl".into(), span: span(3, 14, 3, 15), text: "1.0".into() }],
                }],
            }],
            files_checked: 1,
        };
        let expected = concat!(
            r#"{"diagnostics": [{"code": "E0301", "severity": "error", "message": "expected float, found int", "#,
            r#""file": "bar.kl", "span": {"start": {"line": 3, "col": 14}, "end": {"line": 3, "col": 15}}, "#,
            r#""labels": [{"span": {"start": {"line": 3, "col": 14}, "end": {"line": 3, "col": 15}}, "#,
            r#""message": "float expected because of this annotation"}], "#,
            r#""notes": ["int and float are never converted implicitly"], "#,
            r#""fixes": [{"message": "write 1.0", "edits": [{"file": "bar.kl", "#,
            r#""span": {"start": {"line": 3, "col": 14}, "end": {"line": 3, "col": 15}}, "text": "1.0"}]}]}], "#,
            r#""files_checked": 1}"#,
        );
        assert_eq!(report_to_json(&report), expected);
    }

    #[test]
    fn has_errors_is_false_for_warnings_only() {
        let mut report = Report {
            diagnostics: vec![Diagnostic {
                code: "W0001".into(),
                severity: Severity::Warning,
                message: "m".into(),
                file: "a.kl".into(),
                span: span(1, 1, 1, 1),
                labels: vec![],
                notes: vec![],
                fixes: vec![],
            }],
            files_checked: 1,
        };
        assert!(!report.has_errors());
        report.diagnostics[0].severity = Severity::Error;
        assert!(report.has_errors());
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
        assert_eq!(span_of(source, 6..7), Span { start: Pos { line: 1, col: 3 }, end: Pos { line: 1, col: 4 } });
    }

    #[test]
    fn lines_and_columns_after_a_non_ascii_line() {
        // Line 1 is "ä😀x" plus a newline (8 bytes). On line 2, "é" starts at byte 9 (after "y").
        let source = "ä😀x\nyé";
        assert_eq!(span_of(source, 9..11), Span { start: Pos { line: 2, col: 2 }, end: Pos { line: 2, col: 3 } });
    }

    #[test]
    fn empty_source_has_span_one_one_to_one_one() {
        assert_eq!(span_of("", 0..0), Span { start: Pos { line: 1, col: 1 }, end: Pos { line: 1, col: 1 } });
    }
}

#[cfg(test)]
mod lines_tests {
    use super::*;

    #[test]
    fn the_line_index_gives_the_positions_of_the_text() {
        for source in ["", "\n", "a", "let ä = \"ö\"\n\n  b\n", "one\ntwo", "\n\nx\n"] {
            let lines = Lines::new(source);
            let offsets: Vec<usize> = (0..=source.len()).filter(|at| source.is_char_boundary(*at)).collect();
            for &at in &offsets {
                assert_eq!(lines.pos_at(at), pos_at(source, at), "{source:?} at {at}");
                assert_eq!(lines.span_of(at..source.len()), span_of(source, at..source.len()), "{source:?} from {at}");
            }
        }
    }
}
