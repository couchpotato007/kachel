//! `kachel fmt` (ADR 0088): indentation, spacing and blank lines are unified, and the author's line breaks stay. The
//! formatter only replaces the white space between two tokens, so it cannot change a token or a comment.

use crate::{lex, parse, Kind, SyntaxError};
use std::ops::Range;

/// The blocks of an element that hold properties, written like the element: `hover = { ... }`.
const MODIFIERS: [&str; 5] = ["hover", "focused", "pressed", "starting", "exiting"];
/// The keywords that start a top-level item.
const ITEMS: [&str; 9] = ["fn", "component", "let", "enum", "type", "pub", "local", "import", "test"];
const STEP: usize = 2;

/// A token, or a whole string with its interpolations, which stays as it is written.
struct Piece {
    kind: Kind,
    /// Without the white space at the end of a comment.
    span: Range<usize>,
    /// The number of line breaks before it.
    breaks: usize,
    role: Role,
    /// The number of blocks and brackets that are open before it.
    depth: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Role {
    Open,
    Close,
    None,
}

/// An open block or bracket: the line it is on, the indentation of that line, and whether its braces have spaces inside.
struct Open {
    line: usize,
    indent: usize,
    spaced: bool,
    element: bool,
}

/// The formatted text of a program, or its syntax errors.
pub fn format(text: &str) -> Result<String, Vec<SyntaxError>> {
    let mut out = text.to_string();
    for (span, gap) in format_edits(text)?.into_iter().rev() {
        out.replace_range(span, &gap);
    }
    Ok(out)
}

/// The white space that `format` replaces, in the order of the text: the span and what stands there instead.
pub fn format_edits(text: &str) -> Result<Vec<(Range<usize>, String)>, Vec<SyntaxError>> {
    let (_, errors, _) = parse(text);
    if !errors.is_empty() {
        return Err(errors);
    }
    let pieces = Pieces::new(text);
    let mut edits = Vec::new();
    let mut end = 0;
    for (gap, start, next) in pieces.gaps() {
        if text[end..start] != gap {
            edits.push((end..start, gap));
        }
        end = next;
    }
    Ok(edits)
}

struct Pieces<'a> {
    text: &'a str,
    list: Vec<Piece>,
}

impl<'a> Pieces<'a> {
    fn new(text: &'a str) -> Pieces<'a> {
        let mut list: Vec<Piece> = Vec::new();
        let mut strings = 0;
        for token in lex(text).0 {
            if strings == 0 {
                let start = list.last().map_or(0, |p| p.span.end);
                let breaks = text[start..token.span.start].matches('\n').count();
                let end = token.span.start + text[token.span.clone()].trim_end().len();
                list.push(Piece {
                    kind: token.kind.clone(),
                    span: token.span.start..end,
                    breaks,
                    role: Role::None,
                    depth: 0,
                });
            }
            match token.kind {
                Kind::StrOpen => strings += 1,
                Kind::StrClose => {
                    strings -= 1;
                    if let (0, Some(last)) = (strings, list.last_mut()) {
                        last.kind = Kind::Str;
                        last.span.end = token.span.end;
                    }
                }
                _ => {}
            }
        }
        let mut pieces = Pieces { text, list };
        let mut depth: usize = 0;
        for at in 0..pieces.list.len() {
            let role = pieces.role(at);
            pieces.list[at].role = role;
            pieces.list[at].depth = depth;
            match role {
                Role::Open => depth += 1,
                Role::Close => depth = depth.saturating_sub(1),
                Role::None => {}
            }
        }
        pieces
    }

    fn word(&self, at: usize) -> &str {
        &self.text[self.list[at].span.clone()]
    }

    fn is(&self, at: usize, words: &[&str]) -> bool {
        matches!(self.list.get(at).map(|p| &p.kind), Some(Kind::Punct(w) | Kind::Keyword(w)) if words.contains(w))
    }

    fn is_comment(&self, at: usize) -> bool {
        matches!(self.list[at].kind, Kind::LineComment | Kind::DocComment)
    }

    /// Whether the piece is the first of its line.
    fn starts_line(&self, at: usize) -> bool {
        at == 0 || self.list[at].breaks > 0
    }

    /// The last piece before `at` that is not a comment.
    fn code_before(&self, at: usize) -> Option<usize> {
        (0..at).rev().find(|&k| !self.is_comment(k))
    }

    fn role(&self, at: usize) -> Role {
        let member = at > 0 && self.is(at - 1, &["."]);
        if member {
            return Role::None;
        }
        match self.list[at].kind {
            Kind::Punct("(" | "[" | "{") => Role::Open,
            Kind::Punct(")" | "]" | "}") | Kind::Keyword("end") => Role::Close,
            Kind::Keyword("component" | "do" | "match" | "enum" | "test") => Role::Open,
            Kind::Keyword("fn") if !self.is_function_type(at) => Role::Open,
            Kind::Keyword("if") if !self.is_guard(at) => Role::Open,
            _ => Role::None,
        }
    }

    /// `fn(int) -> int`: a `->` follows the parameters, and there is no `end`.
    fn is_function_type(&self, at: usize) -> bool {
        let mut depth = 0;
        for k in at + 1..self.list.len() {
            if self.is(k, &["(", "[", "{"]) {
                depth += 1;
            } else if self.is(k, &[")", "]", "}"]) {
                depth -= 1;
                if depth == 0 {
                    let next = (k + 1..self.list.len()).find(|&n| !self.is_comment(n));
                    return next.is_some_and(|n| self.is(n, &["->"]));
                }
            } else if depth == 0 {
                return false;
            }
        }
        false
    }

    /// The `if` of an arm, `Some(x) if x > 1 => ...`: a `=>` follows the condition, and no `then`.
    fn is_guard(&self, at: usize) -> bool {
        let mut depth = 0;
        for k in at + 1..self.list.len() {
            if self.is(k, &["(", "[", "{", "if", "do", "match"]) || self.is(k, &["fn"]) && !self.is_function_type(k) {
                depth += 1;
            } else if self.is(k, &[")", "]", "}", "end"]) {
                depth -= 1;
            } else if depth == 0 && self.is(k, &["then", "=>"]) {
                return self.is(k, &["=>"]);
            }
        }
        false
    }

    /// The white space before every piece: what it becomes, and the span of the piece after it.
    fn gaps(&self) -> Vec<(String, usize, usize)> {
        let separated = self.separated_items();
        let mut out = Vec::new();
        let mut open: Vec<Open> = Vec::new();
        let (mut line, mut indent) = (0, 0);
        for (at, piece) in self.list.iter().enumerate() {
            let gap = if piece.kind == Kind::Eof {
                if at == 0 {
                    String::new()
                } else {
                    "\n".into()
                }
            } else if self.starts_line(at) {
                let blank = at > 0 && (separated.contains(&at) || self.keeps_blank(at, line, &open));
                line += 1;
                indent = self.indent(at, &open);
                let breaks = if at == 0 { 0 } else { 1 + usize::from(blank) };
                "\n".repeat(breaks) + &" ".repeat(indent)
            } else {
                self.space(at, open.last())
            };
            out.push((gap, piece.span.start, piece.span.end));
            match piece.role {
                Role::Open => {
                    let element = self.is(at, &["{"]) && self.is_element(at);
                    let spaced = element || self.is_modifier(at, open.last());
                    open.push(Open { line, indent, spaced, element });
                }
                Role::Close => {
                    open.pop();
                }
                Role::None => {}
            }
        }
        out
    }

    /// The brace of `Row { ... }`.
    fn is_element(&self, at: usize) -> bool {
        at > 0
            && self.list[at - 1].kind == Kind::Ident
            && self.word(at - 1).starts_with(|c: char| c.is_ascii_uppercase())
    }

    /// The brace of `hover = { ... }` directly in an element.
    fn is_modifier(&self, at: usize, open: Option<&Open>) -> bool {
        let named = at > 1 && self.is(at, &["{"]) && self.is(at - 1, &["="]) && MODIFIERS.contains(&self.word(at - 2));
        named && open.is_some_and(|o| o.element)
    }

    /// The indentation of the line that starts with the piece `at`: that of the line of the innermost open block, one step
    /// more inside of it, and one step more for a line that continues the expression of the line before. The plugin's
    /// `indent.lua` has the same rule.
    fn indent(&self, at: usize, open: &[Open]) -> usize {
        let closes = self.is(at, &["end", "else", "elseif", ")", "]", "}"]);
        let block = open.last().map_or(0, |o| if closes { o.indent } else { o.indent + STEP });
        let goes_on = self.code_before(at).is_some_and(|k| self.ends_open(k));
        let continues =
            self.is(at, &["|>", "..", "~", "==", "!=", "<=", ">=", "<", ">", "+", "*", "/", "%", "and", "or"]);
        if goes_on || continues {
            block + STEP
        } else {
            block
        }
    }

    /// Whether the expression goes on in the next line after the piece `at`.
    fn ends_open(&self, at: usize) -> bool {
        const OPERATORS: [&str; 23] = [
            "=>", "==", "!=", "<=", ">=", "..", "|>", "=", "~", "+", "-", "*", "/", "%", "<", ">", "->", "+=", "-=",
            "*=", "/=", "and", "or",
        ];
        self.is(at, &OPERATORS)
    }

    /// Whether a blank line of the author before the piece `at` stays: one, and none at the start or the end of a block.
    fn keeps_blank(&self, at: usize, line: usize, open: &[Open]) -> bool {
        let first = open.last().is_some_and(|o| o.line == line)
            || self.code_before(at).is_some_and(|k| {
                let same_line = (k + 1..at).all(|c| !self.starts_line(c));
                same_line && self.is(k, &["then", "else", "do"])
            });
        self.list[at].breaks > 1 && !first && !self.is(at, &["end", "else", "elseif", ")", "]", "}"])
    }

    /// The pieces that get a blank line before them: an item of more than one line is set apart from its neighbours, with
    /// the comments directly above it.
    fn separated_items(&self) -> Vec<usize> {
        let starts: Vec<usize> = (0..self.list.len())
            .filter(|&at| {
                self.starts_line(at)
                    && self.list[at].depth == 0
                    && self.is(at, &ITEMS)
                    && !self.code_before(at).is_some_and(|k| self.ends_open(k) || self.is(k, &["pub", "local"]))
            })
            .collect();
        let several_lines = |k: usize| {
            let end = starts.get(k + 1).copied().unwrap_or(self.list.len() - 1);
            let last = self.code_before(end).unwrap_or(starts[k]);
            (starts[k] + 1..=last).any(|at| self.list[at].breaks > 0)
                || self.text[self.list[starts[k]].span.start..self.list[last].span.end].contains('\n')
        };
        let mut out = Vec::new();
        for (k, &start) in starts.iter().enumerate().skip(1) {
            if several_lines(k - 1) || several_lines(k) {
                let mut lead = start;
                while self.list[lead].breaks == 1 && self.is_comment(lead - 1) && self.starts_line(lead - 1) {
                    lead -= 1;
                }
                out.push(lead);
            }
        }
        out
    }

    /// The white space between two pieces on one line. `open` is the innermost open block or bracket.
    fn space(&self, at: usize, open: Option<&Open>) -> String {
        let before = at - 1;
        if self.is_comment(at) {
            // The author can have aligned the comments of several lines.
            let written = &self.text[self.list[before].span.end..self.list[at].span.start];
            let aligned = !written.is_empty() && written.bytes().all(|b| b == b' ');
            return if aligned { written.into() } else { " ".into() };
        }
        let spaced = open.is_some_and(|o| o.spaced);
        let one = if self.is(before, &["{"]) && self.is(at, &["}"]) {
            false
        } else if self.is(before, &["{"]) || self.is(at, &["}"]) {
            spaced
        } else if self.is(before, &["(", "[", "."]) || self.is(at, &[")", "]", ",", ";", ":", "."]) {
            false
        } else if self.is_sign(before) {
            // `--` would start a comment.
            self.is(at, &["-"])
        } else if self.is(at, &["(", "["]) {
            !(self.is_value(before) && self.list[before].kind != Kind::Str || self.is(before, &["fn"]))
        } else {
            true
        };
        if one {
            " ".into()
        } else {
            String::new()
        }
    }

    /// Whether the piece ends a value: a `-` after it subtracts, and a `(` after it calls.
    fn is_value(&self, at: usize) -> bool {
        match self.list[at].kind {
            Kind::Ident | Kind::Int | Kind::Float | Kind::Length | Kind::Duration | Kind::Color | Kind::Str => true,
            Kind::Punct(p) => matches!(p, ")" | "]" | "}"),
            Kind::Keyword(k) => matches!(k, "end" | "true" | "false") || at > 0 && self.is(at - 1, &["."]),
            _ => false,
        }
    }

    /// Whether the piece is the `-` of a negative value. At the start of a line it always is (ADR 0013).
    fn is_sign(&self, at: usize) -> bool {
        self.is(at, &["-"]) && (self.starts_line(at) || !self.is_value(at - 1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn is(text: &str, wanted: &str) {
        let formatted = format(text).unwrap_or_else(|e| panic!("{text}: {e:?}"));
        assert_eq!(formatted, wanted, "\n--- of\n{text}\n--- is\n{formatted}");
        assert_eq!(format(wanted).as_deref(), Ok(wanted), "a second time");
    }

    #[test]
    fn spacing_is_unified() {
        is(
            "let  a=1+2 *-3\nlet b : [ int ]=[ 1,2 , 3 ]\nlet c = f( a )( b )[ 0 ] . x\n",
            "let a = 1 + 2 * -3\nlet b: [int] = [1, 2, 3]\nlet c = f(a)(b)[0].x\n",
        );
        is("let a = - - 1\nlet b = x- -1\n", "let a = - -1\nlet b = x - -1\n");
        is("let r = { a=1,b = {r with c=2} }\nlet u = ( )\n", "let r = {a = 1, b = {r with c = 2}}\nlet u = ()\n");
        is("type F=fn( int ,[ a ] )->Option [ a ]\n", "type F = fn(int, [a]) -> Option[a]\n");
        is("let f = fn ( x )x|>g end\nlet n = not(a and(b))\n", "let f = fn(x) x |> g end\nlet n = not (a and (b))\n");
        // Package state (ADR 0090) at the top level: the visibility stays, the spacing is unified.
        is("pub state   x=1\nderived y=x\n", "pub state x = 1\nderived y = x\n");
    }

    #[test]
    fn elements_and_modifiers_have_spaces_inside_their_braces() {
        is(
            "component A()\n  Row {gap=1px,hover={gap=2px},Text{text = \"\"},Box { }, paint=[Fill({a=1})]}\nend\n",
            "component A()\n  Row { gap = 1px, hover = { gap = 2px }, Text { text = \"\" }, Box {}, paint = [Fill({a = 1})] }\nend\n",
        );
        // Outside of an element the name says nothing.
        is("let hover = { a = 1 }\n", "let hover = {a = 1}\n");
    }

    #[test]
    fn strings_and_comments_stay() {
        is("let a = \"{ x+1 }  y\"..\"b\"  \n", "let a = \"{ x+1 }  y\" .. \"b\"\n");
        is("let a = 1--  x  \n\nlet bc = 2    -- y\n", "let a = 1 --  x\n\nlet bc = 2    -- y\n");
        is("--  one  \n--- two\n", "--  one\n--- two\n");
    }

    #[test]
    fn lines_are_indented_by_their_blocks() {
        is(
            "fn f(x: int): int\nlet a =\nx\n|> g\nif x > 1 then\n-- c\n1\nelse\nmatch x\n1 if a => 2\n_ =>\n3\nend\nend\nend\n",
            "fn f(x: int): int\n  let a =\n    x\n    |> g\n  if x > 1 then\n    -- c\n    1\n  else\n    match x\n      1 if a => 2\n      _ =>\n        3\n    end\n  end\nend\n",
        );
        is("let a = g({\n    x = 1,\n    }, fn(y)\n    y\n    end)\n", "let a = g({\n  x = 1,\n}, fn(y)\n  y\nend)\n");
        is("type T = {\na: fn(int) -> int,\nb: int,\n}\n", "type T = {\n  a: fn(int) -> int,\n  b: int,\n}\n");
    }

    #[test]
    fn blank_lines_are_unified() {
        is(
            "\n\nlet a = 1\n\n\n\nlet b = 2\nlet c = 3\n-- f\nfn f()\n\n  g()\n\n\n  h()\n\nend\n-- d\nlet d = 4\n\n\n",
            "let a = 1\n\nlet b = 2\nlet c = 3\n\n-- f\nfn f()\n  g()\n\n  h()\nend\n\n-- d\nlet d = 4\n",
        );
        is(
            "fn f()\n  if a then\n\n    b\n\n  else\n\n    c\n  end\nend\n",
            "fn f()\n  if a then\n    b\n  else\n    c\n  end\nend\n",
        );
        is("", "");
        is("\n \n", "");
        is("let a = 1", "let a = 1\n");
        is("let a = 1\r\nlet b = 2\r\n", "let a = 1\nlet b = 2\n");
    }

    #[test]
    fn a_syntax_error_gives_no_text() {
        assert!(format("let a = \n").is_err());
        assert!(format("fn f(\n").is_err());
    }

    fn programs(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("a directory") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                programs(&path, out);
            } else if path.extension().is_some_and(|e| e == "kl") {
                out.push(path);
            }
        }
    }

    /// The tokens as text, each with whether it starts a line.
    fn tokens(text: &str) -> Vec<(String, bool)> {
        let own = |t: crate::Token| (text[t.span].trim_end().to_string(), t.newline_before);
        let mut all: Vec<_> = lex(text).0.into_iter().map(own).collect();
        // White space at the start and the end of the file is not between two tokens.
        all[0].1 = false;
        all.pop();
        all
    }

    /// `text` with other white space between its tokens: no indentation, and none or two spaces where both read the same.
    fn spoiled(text: &str) -> String {
        let pieces = Pieces::new(text);
        let mut out = String::new();
        for (at, piece) in pieces.list.iter().enumerate() {
            let start = if at == 0 { 0 } else { pieces.list[at - 1].span.end };
            let gap = &text[start..piece.span.start];
            if at > 0 && piece.breaks > 0 {
                out.push_str(&"\n".repeat(piece.breaks));
                out.push_str(&" ".repeat(at % 5));
            } else if at > 0 && pieces.is_comment(at) {
                out.push_str(gap);
            } else if at > 0 {
                out.push_str(if gap.is_empty() { "" } else { "  " });
            }
            out.push_str(&text[piece.span.clone()]);
        }
        out
    }

    #[test]
    fn every_program_keeps_its_tokens_and_is_stable() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut paths = Vec::new();
        for dir in ["examples", "tests/golden", "bench", "crates/kachel-std/std"] {
            programs(&root.join(dir), &mut paths);
        }
        let mut formatted = 0;
        for path in &paths {
            let Ok(text) = std::fs::read_to_string(path) else { continue };
            let Ok(once) = format(&text) else { continue };
            let name = path.display();
            assert_eq!(tokens(&once), tokens(&text), "{name}: the tokens stay");
            assert_eq!(format(&once).as_ref(), Ok(&once), "{name}: formatted twice");
            assert_eq!(format(&spoiled(&text)).as_ref(), Ok(&once), "{name}: the white space of the author is gone");
            assert!(once.lines().all(|l| l.trim_end() == l), "{name}: no line ends with white space");
            formatted += 1;
        }
        assert!(formatted > 250, "only {formatted} of {} programs were formatted", paths.len());
    }

    #[test]
    fn the_examples_are_formatted() {
        let mut paths = Vec::new();
        programs(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples"), &mut paths);
        for path in paths {
            let text = std::fs::read_to_string(&path).expect("an example");
            assert!(format(&text).as_ref() == Ok(&text), "run `kachel fmt examples`: {}", path.display());
        }
    }
}
