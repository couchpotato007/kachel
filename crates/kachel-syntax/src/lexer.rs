//! The lexer. It produces the tokens of SPEC section 3 that M1 uses. Comments and doc comments are
//! tokens too (a later formatter needs them); the parser skips them.

use crate::SyntaxError;
use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Ident,
    Int,
    Float,
    /// `8px`, `1.5px`: a `Length` literal (M2). The span includes the unit.
    Length,
    /// `200ms`, `2s`: a `Duration` literal (M2). The span includes the unit.
    Duration,
    /// `#rrggbb` or `#rrggbbaa`: a `Color` literal (M2).
    Color,
    /// A string literal without interpolation: `"..."`.
    Str,
    /// The first piece of an interpolated string, up to and including its `{`: `"a {`.
    StrOpen,
    /// A piece between two interpolations: `} b {`. It starts with the `}` that ends the previous one.
    StrMid,
    /// The last piece of an interpolated string, from the `}` to the closing quote: `} c"`.
    StrClose,
    LineComment,
    DocComment,
    Keyword(&'static str),
    Punct(&'static str),
    /// A malformed token. Its error is already reported, so the parser accepts it silently.
    Invalid,
    Eof,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: Kind,
    pub span: Range<usize>,
    /// Whether a newline lies between the previous token (comments included) and this one. A `(` with
    /// this flag starts a new statement or arm instead of calling the previous expression (ADR 0013).
    pub newline_before: bool,
}

/// All keywords of SPEC section 3, including the M2 ones.
pub const KEYWORDS: &[&str] = &[
    "let", "var", "fn", "return", "if", "then", "elseif", "else", "end", "while", "for", "in", "do",
    "break", "continue", "match", "with", "type", "enum", "pub", "local", "import", "as", "and", "or",
    "not", "true", "false", "try", "test", "where", "component", "state", "derived", "key",
];

/// Operators and punctuation. Two-character operators come before their one-character prefixes.
const PUNCTS: &[&str] = &[
    "..", "==", "!=", "<=", ">=", "+=", "-=", "*=", "/=", "|>", "=>", "->", "+", "-", "*", "/", "%", "<",
    ">", "=", ".", ",", ":", "|", "(", ")", "[", "]", "{", "}", ";",
];

/// The value of an integer literal (`42`, `1_000`, `0xff`, `0b1010`), or `None` if it does not fit in an `i64`
/// or is not a valid literal.
pub fn int_value(text: &str) -> Option<i64> {
    let (radix, digits) = if let Some(rest) = text.strip_prefix("0x") {
        (16, rest)
    } else if let Some(rest) = text.strip_prefix("0b") {
        (2, rest)
    } else {
        (10, text)
    };
    let clean: String = digits.chars().filter(|c| *c != '_').collect();
    i64::from_str_radix(&clean, radix).ok()
}

/// Why a `Duration` literal has no value in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DurationError {
    /// The value is not a whole number of milliseconds (`1.5ms`, `0.0005s`).
    NotWhole,
    /// The value does not fit in an `i64` of milliseconds.
    Range,
}

/// The value in milliseconds of a `Duration` literal (`200ms`, `2s`, `1.5s`, `1e2ms`). `text` includes the unit.
/// The arithmetic is exact: a decimal literal is never rounded.
pub fn duration_ms(text: &str) -> Result<i64, DurationError> {
    let (number, unit_exp) = match text.strip_suffix("ms") {
        Some(n) => (n, 0i64),
        None => (text.strip_suffix('s').unwrap_or(text), 3),
    };
    let clean: String = number.chars().filter(|c| *c != '_').collect();
    let (mantissa, exp) = match clean.find(['e', 'E']) {
        Some(i) => (&clean[..i], clean[i + 1..].parse::<i64>().map_err(|_| DurationError::Range)?),
        None => (clean.as_str(), 0),
    };
    let (int_part, frac_part) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{int_part}{frac_part}");
    let digits = digits.trim_start_matches('0');
    if digits.is_empty() {
        return Ok(0);
    }
    // The value is digits * 10^scale milliseconds.
    let scale = exp
        .checked_sub(frac_part.len() as i64)
        .and_then(|s| s.checked_add(unit_exp))
        .ok_or(DurationError::Range)?;
    if scale > 0 {
        // A value of more than 19 digits does not fit an i64; the check keeps the string short.
        if scale > 19 {
            return Err(DurationError::Range);
        }
        let mut value = digits.to_string();
        value.extend(std::iter::repeat_n('0', scale as usize));
        return value.parse::<i64>().map_err(|_| DurationError::Range);
    }
    // The last `k` digits are the fraction: they must all be zero.
    let k = scale.unsigned_abs() as usize;
    if k > digits.len() || digits[digits.len() - k..].bytes().any(|b| b != b'0') {
        return Err(DurationError::NotWhole);
    }
    let head = &digits[..digits.len() - k];
    if head.is_empty() {
        return Ok(0);
    }
    head.parse::<i64>().map_err(|_| DurationError::Range)
}

/// The value of a `Length` literal (`8px`, `1.5px`, `1e2px`) in pixels. `None` if it is out of range.
pub fn length_px(text: &str) -> Option<f64> {
    let number = text.strip_suffix("px")?;
    let clean: String = number.chars().filter(|c| *c != '_').collect();
    clean.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// The value of a `Color` literal `#rrggbb` or `#rrggbbaa` as RGBA bytes. `None` if the literal is malformed.
pub fn color_rgba(text: &str) -> Option<[u8; 4]> {
    let hex = text.strip_prefix('#')?;
    if !(hex.len() == 6 || hex.len() == 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut rgba = [0xff; 4];
    for (i, byte) in rgba.iter_mut().enumerate().take(hex.len() / 2) {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(rgba)
}

/// The units of number literals (M2): `px` gives a `Length`, `ms` and `s` a `Duration`.
const UNITS: &[&str] = &["px", "ms", "s"];

/// Lexes the whole source. The last token is always `Eof`.
pub fn lex(src: &str) -> (Vec<Token>, Vec<SyntaxError>) {
    let mut lexer = Lexer {
        src,
        pos: 0,
        tokens: Vec::new(),
        errors: Vec::new(),
        braces: Vec::new(),
    };
    lexer.run();
    lexer.tokens.push(Token {
        kind: Kind::Eof,
        span: src.len()..src.len(),
        newline_before: false,
    });
    // The gap before a token holds only whitespace, so a newline in it is a newline before the token.
    let mut prev_end = 0;
    for token in &mut lexer.tokens {
        token.newline_before = src[prev_end..token.span.start].contains('\n');
        prev_end = token.span.end;
    }
    (lexer.tokens, lexer.errors)
}

struct Lexer<'a> {
    src: &'a str,
    pos: usize,
    tokens: Vec<Token>,
    errors: Vec<SyntaxError>,
    /// One entry per open interpolation `{`: the number of plain `{` opened inside it and not closed.
    /// A `}` that finds 0 there closes the interpolation and continues the string.
    braces: Vec<usize>,
}

impl<'a> Lexer<'a> {
    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    /// Emits a token from the current position to `end` and moves past it.
    fn emit(&mut self, kind: Kind, end: usize) {
        self.tokens.push(Token {
            kind,
            span: self.pos..end,
            newline_before: false,
        });
        self.pos = end;
    }

    fn error(&mut self, code: &'static str, message: String, span: Range<usize>) {
        self.errors.push(SyntaxError { code, message, span });
    }

    /// The end of the run of bytes from `from` that satisfy `pred`.
    fn scan(&self, from: usize, pred: impl Fn(u8) -> bool) -> usize {
        let bytes = self.src.as_bytes();
        let mut end = from;
        while end < bytes.len() && pred(bytes[end]) {
            end += 1;
        }
        end
    }

    fn run(&mut self) {
        while let Some(c) = self.rest().chars().next() {
            let start = self.pos;
            if c.is_whitespace() {
                self.pos += c.len_utf8();
            } else if self.rest().starts_with("--") {
                let end = self.rest().find('\n').map_or(self.src.len(), |i| start + i);
                let kind = if self.rest().starts_with("---") {
                    Kind::DocComment
                } else {
                    Kind::LineComment
                };
                self.emit(kind, end);
            } else if c.is_ascii_alphabetic() || c == '_' {
                let end = self.scan(start, |b| b.is_ascii_alphanumeric() || b == b'_');
                let word = &self.src[start..end];
                let kind = match KEYWORDS.iter().find(|k| **k == word) {
                    Some(k) => Kind::Keyword(*k),
                    None => Kind::Ident,
                };
                self.emit(kind, end);
            } else if c.is_ascii_digit() {
                self.number();
            } else if c == '#' {
                self.color();
            } else if c == '"' {
                self.string_piece(true);
            } else if c == '}' && self.braces.last() == Some(&0) {
                self.braces.pop();
                self.string_piece(false);
            } else if let Some(p) = PUNCTS.iter().find(|p| self.rest().starts_with(**p)) {
                let p: &'static str = *p;
                match (p, self.braces.last_mut()) {
                    ("{", Some(depth)) => *depth += 1,
                    ("}", Some(depth)) => *depth -= 1,
                    _ => {}
                }
                self.emit(Kind::Punct(p), start + p.len());
            } else {
                let len = c.len_utf8();
                self.error(
                    "E0103",
                    format!("unexpected character `{c}`"),
                    start..start + len,
                );
                self.pos += len;
            }
        }
    }

    /// Numbers: decimal ints and floats, `0x` and `0b` ints. Malformed numbers become `Invalid` tokens.
    fn number(&mut self) {
        let src = self.src;
        let start = self.pos;
        if src[start..].starts_with("0x") || src[start..].starts_with("0b") {
            let end = self.scan(start + 2, |b| b.is_ascii_alphanumeric() || b == b'_');
            let text = &src[start..end];
            let digits = &text[2..];
            let digit_ok: fn(char) -> bool = if text.starts_with("0x") {
                |c| c.is_ascii_hexdigit()
            } else {
                |c| c == '0' || c == '1'
            };
            let valid = digits.chars().any(|c| c != '_')
                && digits.chars().all(|c| c == '_' || digit_ok(c));
            if !valid {
                self.error("E0102", format!("invalid number literal `{text}`"), start..end);
                self.emit(Kind::Invalid, end);
            } else if crate::lexer::int_value(text).is_none() {
                self.error(
                    "E0102",
                    format!("integer literal out of range `{text}`"),
                    start..end,
                );
                self.emit(Kind::Invalid, end);
            } else {
                self.emit(Kind::Int, end);
            }
            return;
        }

        let bytes = src.as_bytes();
        let is_digit_us = |b: u8| b.is_ascii_digit() || b == b'_';
        let mut end = self.scan(start, is_digit_us);
        let mut is_float = false;
        if bytes.get(end) == Some(&b'.') {
            if bytes.get(end + 1).is_some_and(|b| b.is_ascii_digit()) {
                is_float = true;
                end = self.scan(end + 1, is_digit_us);
            } else if bytes.get(end + 1) != Some(&b'.') {
                // `1.` is an error; `1..2` is an int followed by `..`.
                let stop = end + 1;
                self.error(
                    "E0102",
                    format!("invalid float literal `{}`: a `.` needs a digit after it", &src[start..stop]),
                    start..stop,
                );
                self.emit(Kind::Invalid, stop);
                return;
            }
        }
        if matches!(bytes.get(end), Some(b'e' | b'E')) {
            // An exponent needs a digit; without one, the `e` is left to the unit check below.
            let mut e = end + 1;
            if matches!(bytes.get(e), Some(b'+' | b'-')) {
                e += 1;
            }
            if bytes.get(e).is_some_and(|b| b.is_ascii_digit()) {
                is_float = true;
                end = self.scan(e, is_digit_us);
            }
        }
        let word_end = self.scan(end, |b| b.is_ascii_alphanumeric() || b == b'_');
        let suffix = &src[end..word_end];
        let text = &src[start..end];
        let malformed = text.ends_with('_') || text.contains("_.") || text.contains("_e") || text.contains("_E");
        if malformed || (!suffix.is_empty() && !UNITS.contains(&suffix)) {
            // The whole word is the bad literal: a malformed number, or a number with an unknown unit.
            let word = &src[start..word_end];
            if malformed {
                self.error("E0102", format!("invalid number literal `{word}`"), start..word_end);
            } else {
                self.error(
                    "E0109",
                    format!("unknown unit `{suffix}` on number `{word}`: the units are px, ms and s"),
                    start..word_end,
                );
            }
            self.emit(Kind::Invalid, word_end);
        } else if !suffix.is_empty() {
            self.unit_literal(start, word_end, suffix);
        } else if is_float {
            match text.replace('_', "").parse::<f64>() {
                Ok(v) if v.is_finite() => self.emit(Kind::Float, end),
                _ => {
                    self.error("E0102", format!("float literal out of range `{text}`"), start..end);
                    self.emit(Kind::Invalid, end);
                }
            }
        } else if int_value(text).is_some() {
            self.emit(Kind::Int, end);
        } else {
            self.error("E0102", format!("integer literal out of range `{text}`"), start..end);
            self.emit(Kind::Invalid, end);
        }
    }

    /// A number with a unit (`8px`, `200ms`, `2s`), from `start` to `end`. `unit` is the suffix.
    fn unit_literal(&mut self, start: usize, end: usize, unit: &str) {
        let word = &self.src[start..end];
        if unit == "px" {
            if length_px(word).is_some() {
                self.emit(Kind::Length, end);
            } else {
                self.error("E0102", format!("float literal out of range `{word}`"), start..end);
                self.emit(Kind::Invalid, end);
            }
            return;
        }
        match duration_ms(word) {
            Ok(_) => self.emit(Kind::Duration, end),
            Err(DurationError::NotWhole) => {
                self.error(
                    "E0110",
                    format!("duration `{word}` is not a whole number of milliseconds"),
                    start..end,
                );
                self.emit(Kind::Invalid, end);
            }
            Err(DurationError::Range) => {
                self.error("E0110", format!("duration `{word}` is out of range"), start..end);
                self.emit(Kind::Invalid, end);
            }
        }
    }

    /// A color literal: `#` and the hex digits after it, which must be 6 or 8 in number.
    fn color(&mut self) {
        let start = self.pos;
        let end = self.scan(start + 1, |b| b.is_ascii_alphanumeric());
        let word = &self.src[start..end];
        if color_rgba(word).is_some() {
            self.emit(Kind::Color, end);
        } else {
            self.error(
                "E0111",
                format!("malformed color `{word}`: write `#` and 6 or 8 hex digits"),
                start..end,
            );
            self.emit(Kind::Invalid, end);
        }
    }

    /// One piece of a string literal, starting at the current position: the opening `"` (`first`)
    /// or the `}` that closes an interpolation. The piece ends with the closing `"`, or with the `{`
    /// that opens the next interpolation. Strings do not span lines.
    fn string_piece(&mut self, first: bool) {
        let src = self.src;
        let start = self.pos;
        let mut i = start + 1;
        loop {
            let rest = &src[i..];
            match rest.chars().next() {
                None | Some('\n') => {
                    self.error(
                        "E0104",
                        "unterminated string: a string must end on the line where it starts".into(),
                        start..i,
                    );
                    self.emit(Kind::Invalid, i);
                    return;
                }
                Some('"') => {
                    let kind = if first { Kind::Str } else { Kind::StrClose };
                    self.emit(kind, i + 1);
                    return;
                }
                Some('{') => {
                    let kind = if first { Kind::StrOpen } else { Kind::StrMid };
                    self.emit(kind, i + 1);
                    self.braces.push(0);
                    return;
                }
                Some('\\') => {
                    let (len, value) = escape(rest);
                    if value.is_none() {
                        let text = &rest[..len];
                        let message = if text.starts_with("\\u") {
                            format!("invalid unicode escape `{text}`")
                        } else {
                            format!("invalid escape sequence `{text}`")
                        };
                        self.error("E0107", message, i..i + len);
                    }
                    i += len;
                }
                Some(c) => i += c.len_utf8(),
            }
        }
    }
}

/// Reads the escape sequence at the start of `rest` (which starts with a backslash). Returns its
/// length in bytes and its value, or `None` if it is not one of SPEC section 3's escapes. An
/// invalid sequence has the length of what was read; a newline is never part of it.
fn escape(rest: &str) -> (usize, Option<char>) {
    let after = &rest[1..];
    match after.chars().next() {
        Some('n') => (2, Some('\n')),
        Some('t') => (2, Some('\t')),
        Some('\\') => (2, Some('\\')),
        Some('"') => (2, Some('"')),
        Some('{') => (2, Some('{')),
        Some('u') if after[1..].starts_with('{') => {
            // `\u{` HEX `}` with one to six hex digits; the value must be a Unicode scalar value.
            let body = &after[2..];
            let digits = body.bytes().take_while(u8::is_ascii_hexdigit).count();
            let closed = (1..=6).contains(&digits) && body[digits..].starts_with('}');
            if closed {
                let value = u32::from_str_radix(&body[..digits], 16).ok().and_then(char::from_u32);
                (3 + digits + 1, value)
            } else {
                (3 + digits, None)
            }
        }
        Some(c) if c != '\n' => (1 + c.len_utf8(), None),
        _ => (1, None),
    }
}

/// The value of a string piece's text (without its delimiters), with escapes decoded. Only pieces
/// the lexer accepted are decoded; an invalid escape is kept as written.
pub fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        if rest.starts_with('\\') {
            let (len, value) = escape(rest);
            match value {
                Some(c) => out.push(c),
                None => out.push_str(&rest[..len]),
            }
            i += len;
        } else {
            let c = rest.chars().next().expect("i < len");
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}


#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<Kind> {
        lex(src).0.into_iter().map(|t| t.kind).collect()
    }

    #[test]
    fn int_literal_forms_are_lexed_and_valued() {
        assert_eq!(
            kinds("42 1_000 0xff 0b1010"),
            vec![Kind::Int, Kind::Int, Kind::Int, Kind::Int, Kind::Eof]
        );
        assert_eq!(int_value("1_000"), Some(1000));
        assert_eq!(int_value("0xff"), Some(255));
        assert_eq!(int_value("0b1010"), Some(10));
        assert_eq!(int_value("9223372036854775808"), None);
    }

    #[test]
    fn float_literal_forms_are_lexed() {
        assert_eq!(
            kinds("1.0 1e-3 2.5e10"),
            vec![Kind::Float, Kind::Float, Kind::Float, Kind::Eof]
        );
    }

    #[test]
    fn a_dot_without_a_digit_is_an_error_but_a_range_is_not() {
        let (_, errors) = lex("1.");
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code, "E0102");
        assert!(lex("1..2").1.is_empty());
        assert_eq!(kinds("1..2"), vec![Kind::Int, Kind::Punct(".."), Kind::Int, Kind::Eof]);
    }

    #[test]
    fn comments_are_tokens_and_doc_comments_are_distinct() {
        assert_eq!(
            kinds("-- note\n--- doc\n1"),
            vec![Kind::LineComment, Kind::DocComment, Kind::Int, Kind::Eof]
        );
    }

    #[test]
    fn unit_and_color_literals_are_lexed() {
        assert_eq!(
            kinds("8px 1.5px 1e2px 200ms 2s #ff8800 #ff880080"),
            vec![
                Kind::Length,
                Kind::Length,
                Kind::Length,
                Kind::Duration,
                Kind::Duration,
                Kind::Color,
                Kind::Color,
                Kind::Eof
            ]
        );
    }

    #[test]
    fn durations_are_exact_whole_milliseconds() {
        assert_eq!(duration_ms("200ms"), Ok(200));
        assert_eq!(duration_ms("2s"), Ok(2000));
        assert_eq!(duration_ms("1.5s"), Ok(1500));
        assert_eq!(duration_ms("1.001s"), Ok(1001));
        assert_eq!(duration_ms("1e2ms"), Ok(100));
        assert_eq!(duration_ms("2_000ms"), Ok(2000));
        assert_eq!(duration_ms("0.000s"), Ok(0));
        assert_eq!(duration_ms("2000.0ms"), Ok(2000));
        assert_eq!(duration_ms("1.5ms"), Err(DurationError::NotWhole));
        assert_eq!(duration_ms("0.0005s"), Err(DurationError::NotWhole));
        assert_eq!(duration_ms("9223372036854775807ms"), Ok(i64::MAX));
        assert_eq!(duration_ms("9223372036854775808ms"), Err(DurationError::Range));
        assert_eq!(duration_ms("9223372036854776s"), Err(DurationError::Range));
        assert_eq!(duration_ms("1e400s"), Err(DurationError::Range));
    }

    #[test]
    fn colors_need_six_or_eight_hex_digits() {
        assert_eq!(color_rgba("#FF8800"), Some([0xff, 0x88, 0x00, 0xff]));
        assert_eq!(color_rgba("#ff880080"), Some([0xff, 0x88, 0x00, 0x80]));
        assert_eq!(color_rgba("#fff"), None);
        assert_eq!(color_rgba("#ggggggg"), None);
        assert_eq!(color_rgba("#1234567"), None);
    }

    #[test]
    fn unknown_units_and_bad_durations_are_reported_with_codes() {
        assert_eq!(lex("8pt").1[0].code, "E0109");
        assert_eq!(lex("3em").1[0].code, "E0109");
        assert_eq!(lex("1.5ms").1[0].code, "E0110");
        assert_eq!(lex("#12").1[0].code, "E0111");
    }
}
