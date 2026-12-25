//! What stands before a position of a file, read from its tokens: which blocks and brackets are open, and what can stand there.
//! The text at the position is unfinished, so its tree says little (ADR 0087). For `complete` and `signature_help`.

use kachel_syntax::{lex, Kind, Token};
use std::collections::HashSet;

/// The props that hold a modifier block.
pub(crate) const MODIFIERS: [&str; 5] = ["hover", "focused", "pressed", "starting", "exiting"];
/// The keywords that start an item.
pub(crate) const ITEM_KEYWORDS: [&str; 11] =
    ["fn", "component", "let", "state", "derived", "enum", "type", "pub", "local", "import", "test"];
/// The keywords that start an expression.
pub(crate) const VALUE_KEYWORDS: [&str; 7] = ["if", "match", "fn", "true", "false", "not", "try"];

/// What can stand at the position.
pub(crate) enum Context {
    Nothing,
    Keywords(Vec<&'static str>),
    Type,
    /// After the `.` with this index: the contents of a package or an enum, or the fields of a record. The flag says that a
    /// type stands there.
    Member(usize, bool),
    /// An entry of the element whose `{` has this index: a prop, or a child with these keywords.
    Entry(usize, Vec<&'static str>),
    /// The pattern of an arm of the `match` with this index.
    Pattern(usize),
    /// A value, with the keywords that can stand there besides the names.
    Value(Vec<&'static str>),
}

/// A block or a bracket that is open at a token: its keyword or bracket, and the index of the token that opened it. The
/// `do` of a loop takes the place of its `for` or `while`, and `else` that of the branch before it.
#[derive(Clone, PartialEq)]
pub(crate) struct Open {
    pub(crate) by: &'static str,
    pub(crate) at: usize,
}

impl Open {
    pub(crate) fn is_bracket(&self) -> bool {
        matches!(self.by, "(" | "[" | "{" | "string")
    }
}

/// The tokens of a file before a position.
pub(crate) struct Cursor {
    pub(crate) tokens: Vec<Token>,
    pub(crate) text: String,
    /// The number of tokens that end before the word at the position.
    pub(crate) before: usize,
    /// The start of the word at the position.
    pub(crate) word: usize,
    /// What is open before each token, up to the word.
    pub(crate) open: Vec<Vec<Open>>,
}

impl Cursor {
    /// `None` inside a comment, a string or a number, where no name can stand.
    pub(crate) fn new(text: &str, offset: usize) -> Option<Cursor> {
        let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let word = text[..offset].trim_end_matches(is_word).len();
        let (all, _) = lex(text);
        let inside = |t: &Token| match t.kind {
            Kind::LineComment | Kind::DocComment => t.span.start < offset && offset <= t.span.end,
            Kind::Str | Kind::StrOpen | Kind::StrMid | Kind::StrClose | Kind::Color => {
                t.span.start < offset && offset < t.span.end
            }
            Kind::Invalid => t.span.start < word && word < t.span.end,
            _ => false,
        };
        if text[word..].starts_with(|c: char| c.is_ascii_digit()) && word < offset || all.iter().any(inside) {
            return None;
        }
        let tokens: Vec<Token> =
            all.into_iter().filter(|t| !matches!(t.kind, Kind::LineComment | Kind::DocComment)).collect();
        let before = tokens.iter().take_while(|t| t.span.end <= word && !matches!(t.kind, Kind::Eof)).count();
        // `1.` is a broken number, not a value with a member.
        if text[..word].ends_with('.') && before > 0 && !matches!(tokens[before - 1].kind, Kind::Punct("." | "..")) {
            return None;
        }
        Some(Cursor::with(tokens, text, before, word))
    }

    pub(crate) fn with(tokens: Vec<Token>, text: &str, before: usize, word: usize) -> Cursor {
        let mut cursor = Cursor { tokens, text: text.to_string(), before, word, open: Vec::new() };
        cursor.open = cursor.nesting();
        cursor
    }

    /// Like `new`, but inside a string, a number or another word too: the word is the token that contains the position.
    /// `None` inside a comment.
    pub(crate) fn inside(text: &str, offset: usize) -> Option<Cursor> {
        let (all, _) = lex(text);
        let is_comment = |t: &Token| matches!(t.kind, Kind::LineComment | Kind::DocComment);
        if all.iter().any(|t| is_comment(t) && t.span.start < offset && offset <= t.span.end) {
            return None;
        }
        let tokens: Vec<Token> = all.into_iter().filter(|t| !is_comment(t)).collect();
        let before = tokens.iter().take_while(|t| t.span.end <= offset && t.kind != Kind::Eof).count();
        let word = tokens[before].span.start.min(offset);
        Some(Cursor::with(tokens, text, before, word))
    }

    pub(crate) fn text(&self, at: usize) -> &str {
        &self.text[self.tokens[at].span.clone()]
    }

    pub(crate) fn is(&self, at: usize, what: &str) -> bool {
        matches!(self.tokens[at].kind, Kind::Punct(k) | Kind::Keyword(k) if k == what)
    }

    /// Whether a new line starts between the token before the word and the word.
    pub(crate) fn at_line_start(&self) -> bool {
        self.before == 0 || self.text[self.tokens[self.before - 1].span.end..self.word].contains('\n')
    }

    /// What is open before each token. An item at the start of a line closes everything, so that a missing `end` above
    /// does not matter.
    pub(crate) fn nesting(&self) -> Vec<Vec<Open>> {
        let mut out = Vec::with_capacity(self.before + 1);
        let mut open: Vec<Open> = Vec::new();
        for at in 0..self.before {
            let token = &self.tokens[at];
            let start = token.span.start;
            if matches!(token.kind, Kind::Keyword(k) if ITEM_KEYWORDS.contains(&k))
                && (start == 0 || self.text[..start].ends_with('\n'))
            {
                open.clear();
            }
            out.push(open.clone());
            let close = |open: &mut Vec<Open>, by: &str| {
                if let Some(i) = open.iter().rposition(|o| o.by == by) {
                    // A bracket does not close a block around it.
                    if open[i..].iter().all(Open::is_bracket) {
                        open.truncate(i);
                    }
                }
            };
            let last_block = open.iter().rposition(|o| !o.is_bracket());
            match token.kind {
                Kind::Punct(by @ ("(" | "[" | "{")) => open.push(Open { by, at }),
                Kind::StrOpen => open.push(Open { by: "string", at }),
                Kind::Punct(")") => close(&mut open, "("),
                Kind::Punct("]") => close(&mut open, "["),
                Kind::Punct("}") => close(&mut open, "{"),
                Kind::StrClose => close(&mut open, "string"),
                Kind::Keyword("fn") if self.is_fn_type(at) => {}
                Kind::Keyword(by @ ("fn" | "component" | "test" | "enum" | "if" | "match" | "for" | "while")) => {
                    open.push(Open { by, at });
                }
                Kind::Keyword("do") => match last_block {
                    Some(i) if matches!(open[i].by, "for" | "while") => {
                        open.truncate(i + 1);
                        open[i].by = "do";
                    }
                    _ => open.push(Open { by: "do", at }),
                },
                Kind::Keyword("else" | "elseif") => {
                    if let Some(i) = last_block {
                        open.truncate(i);
                    }
                    let by = if self.is(at, "else") { "else" } else { "if" };
                    open.push(Open { by, at });
                }
                Kind::Keyword("end") => {
                    if let Some(i) = last_block {
                        open.truncate(i);
                    }
                }
                _ => {}
            }
        }
        out.push(open);
        out
    }

    /// Whether the `fn` at `at` starts a function type, `fn(T) -> R`, which has no `end`.
    pub(crate) fn is_fn_type(&self, at: usize) -> bool {
        let mut depth = 0usize;
        for i in at + 1..self.tokens.len() {
            match self.tokens[i].kind {
                Kind::Punct("(") => depth += 1,
                Kind::Punct(")") if depth == 1 => return self.is(i + 1, "->"),
                Kind::Punct(")") => depth = depth.saturating_sub(1),
                _ if depth == 0 => return false,
                _ => {}
            }
        }
        false
    }

    /// What is open at the word.
    pub(crate) fn here(&self) -> &[Open] {
        self.open.last().expect("the nesting has an entry for the word")
    }

    /// Whether a type stands before the token `at`, seen from the tokens to its left.
    pub(crate) fn is_type_place(&self, at: usize) -> bool {
        let Some(prev) = at.checked_sub(1) else { return false };
        match self.tokens[prev].kind {
            Kind::Punct(":" | "->") => true,
            Kind::Punct("=") => {
                // `type Name[a] =`
                let line = (0..=prev).rev().find(|&i| i == 0 || self.tokens[i].newline_before).unwrap_or(0);
                (line..prev).any(|i| self.is(i, "type"))
            }
            Kind::Punct("(" | "[" | "," | "{") => {
                let bracket = self.open[at].last();
                let Some(open) = bracket.filter(|o| o.is_bracket()) else { return false };
                let Some(outer) = open.at.checked_sub(1) else { return false };
                match (open.by, &self.tokens[outer].kind) {
                    // `Map[`, `pkg.Name[`: the arguments of a type.
                    ("[", Kind::Ident) => {
                        let qualified = outer >= 2 && self.is(outer - 1, ".");
                        self.is_type_place(if qualified { outer - 2 } else { outer })
                    }
                    // The parameters of a function type.
                    ("(", Kind::Keyword("fn")) => self.is_type_place(outer),
                    // The fields of a variant.
                    ("(", Kind::Ident) => {
                        self.open[at].iter().rev().find(|o| !o.is_bracket()).is_some_and(|o| o.by == "enum")
                    }
                    ("{", _) => false,
                    _ => self.is_type_place(open.at),
                }
            }
            _ => false,
        }
    }

    /// Whether the word names something new, in the head of a function, a component or an enum.
    pub(crate) fn is_in_head(&self) -> bool {
        let here = self.here();
        let brackets = here.iter().rev().take_while(|o| o.is_bracket()).count();
        let (blocks, brackets) = here.split_at(here.len() - brackets);
        let Some(block) = blocks.last() else { return false };
        if block.by == "enum" {
            return true;
        }
        if !matches!(block.by, "fn" | "component") {
            return false;
        }
        // The list of the head comes directly after the keyword, or after the name.
        let first = if self.tokens.get(block.at + 1).is_some_and(|t| t.kind == Kind::Ident) { 2 } else { 1 };
        brackets.first().is_some_and(|b| b.at == block.at + first) && !self.is(self.before - 1, "=")
    }

    pub(crate) fn context(&self) -> Context {
        let here = self.here();
        let block = here.iter().rev().find(|o| !o.is_bracket());
        let in_bracket = here.last().is_some_and(Open::is_bracket);
        let line_start = self.at_line_start();
        let prev = self.before.checked_sub(1).map(|at| &self.tokens[at].kind);
        // The name after a dot is on its line (ADR 0013).
        if let (Some(Kind::Punct(".")), false) = (prev, line_start) {
            let Some(base) = self.before.checked_sub(2) else { return Context::Nothing };
            return Context::Member(self.before - 1, self.is_type_place(base));
        }
        match prev {
            Some(Kind::Keyword("pub" | "local")) => {
                return Context::Keywords(vec!["fn", "component", "let", "state", "derived", "enum", "type"])
            }
            Some(Kind::Keyword("let" | "var" | "state" | "derived" | "for" | "as" | "component" | "enum" | "type")) => {
                return Context::Nothing;
            }
            Some(Kind::Keyword("fn" | "import" | "test")) if !in_bracket => return Context::Nothing,
            _ => {}
        }
        if self.is_type_place(self.before) {
            return Context::Type;
        }
        if self.is_in_head() {
            return Context::Nothing;
        }
        // An operand on the same line is followed by an operator or by the keyword of its head.
        let operand = match prev {
            Some(Kind::Punct(p)) => matches!(*p, ")" | "]" | "}"),
            Some(Kind::Keyword(k)) => matches!(*k, "true" | "false" | "end"),
            Some(Kind::StrOpen | Kind::StrMid | Kind::Invalid) | None => false,
            Some(_) => true,
        };
        // The end of the head of a function: its body can stand on the same line.
        let after_head = block.is_some_and(|b| {
            matches!(b.by, "fn" | "component") && prev == Some(&Kind::Punct(")")) && self.closes_head(b.at)
        });
        if operand && !line_start && !after_head {
            let mut keywords = vec!["and", "or"];
            match block.map(|b| b.by) {
                Some("if") => keywords.push("then"),
                Some("while") => keywords.push("do"),
                Some("for") => keywords.extend(["in", "key", "do"]),
                Some("match") => keywords.push("if"),
                _ => {}
            }
            return Context::Keywords(keywords);
        }
        if line_start && !in_bracket {
            let continues = matches!(prev, Some(Kind::Punct(p)) if !matches!(*p, ")" | "]" | "}" | "."));
            if continues {
                return Context::Value(VALUE_KEYWORDS.to_vec());
            }
            if let Some(block) = block.filter(|b| b.by == "match") {
                return Context::Pattern(block.at);
            }
            let Some(block) = block else { return Context::Keywords(ITEM_KEYWORDS.to_vec()) };
            let mut keywords = VALUE_KEYWORDS.to_vec();
            keywords.extend(["let", "var", "return", "for", "while", "end"]);
            if here.iter().any(|o| o.by == "do") {
                keywords.extend(["break", "continue"]);
            }
            match block.by {
                "component" => keywords.extend(["state", "derived"]),
                "if" => keywords.extend(["else", "elseif"]),
                _ => {}
            }
            return Context::Value(keywords);
        }
        let mut keywords = VALUE_KEYWORDS.to_vec();
        let starts_entry = operand || matches!(prev, Some(Kind::Punct("{" | ",")));
        if let Some(open) = here.last().filter(|o| starts_entry && self.block_of(o).is_some()) {
            keywords.push("for");
            return Context::Entry(open.at, keywords);
        }
        Context::Value(keywords)
    }

    /// The index of the name of the element whose entries the bracket holds, and whether it is a modifier block of it
    /// (`hover = {`). `None` for the bracket of a record.
    pub(crate) fn block_of(&self, open: &Open) -> Option<(usize, bool)> {
        let before = open.at.checked_sub(1).filter(|_| open.by == "{")?;
        if self.tokens[before].kind == Kind::Ident && self.text(before).starts_with(|c: char| c.is_ascii_uppercase()) {
            return Some((before, false));
        }
        let name = before.checked_sub(1).filter(|&n| self.is(before, "=") && MODIFIERS.contains(&self.text(n)))?;
        match self.block_of(self.open[name].last()?)? {
            (element, false) => Some((element, true)),
            _ => None,
        }
    }

    /// The names that the entries in the bracket with the index `open` set, before and after the word. They are read from
    /// the tokens, because the tree does not hold the entries that a syntax error hides.
    pub(crate) fn entries_set(&self, open: usize) -> HashSet<&str> {
        let mut out = HashSet::new();
        let mut depth = 0usize;
        for at in open + 1..self.tokens.len() {
            let token = &self.tokens[at];
            match token.kind {
                Kind::Punct("(" | "[" | "{") | Kind::StrOpen => depth += 1,
                Kind::Punct(")" | "]" | "}") | Kind::StrClose if depth == 0 => break,
                Kind::Punct(")" | "]" | "}") | Kind::StrClose => depth -= 1,
                // The next item: the bracket is not closed.
                Kind::Keyword(k) if ITEM_KEYWORDS.contains(&k) && self.text[..token.span.start].ends_with('\n') => {
                    break;
                }
                Kind::Ident if depth == 0 && token.span.start != self.word => {
                    let starts = token.newline_before || matches!(self.tokens[at - 1].kind, Kind::Punct("{" | ","));
                    let next = &self.tokens[at + 1];
                    let ends = next.newline_before || matches!(next.kind, Kind::Punct("=" | "," | "}"));
                    if starts && ends {
                        out.insert(self.text(at));
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// The call whose arguments the bracket with the index `open` holds: the end of the name that is called, and the index
    /// of the argument before the token `at`. The value before a `|>` is the first argument.
    pub(crate) fn call_at(&self, open: usize, at: usize) -> Option<(usize, usize)> {
        let name = open.checked_sub(1).filter(|&n| self.is(open, "(") && self.tokens[n].kind == Kind::Ident)?;
        let mut first = name;
        while first >= 2 && self.is(first - 1, ".") && self.tokens[first - 2].kind == Kind::Ident {
            first -= 2;
        }
        // The head of a declaration, or a new statement (ADR 0013).
        let declares = first > 0 && matches!(self.tokens[first - 1].kind, Kind::Keyword("fn" | "component"));
        if declares || self.tokens[open].newline_before {
            return None;
        }
        let piped = first > 0 && self.is(first - 1, "|>");
        let commas = (open + 1..at).filter(|&i| self.is(i, ",") && self.open[i] == self.open[open + 1]).count();
        Some((self.tokens[name].span.end, commas + usize::from(piped)))
    }

    /// Whether the bracket before the word closes the list in the head of the function whose keyword is at `at`.
    pub(crate) fn closes_head(&self, at: usize) -> bool {
        let list = at + if self.tokens[at + 1].kind == Kind::Ident { 2 } else { 1 };
        let mut depth = 0usize;
        for i in list..self.before {
            match self.tokens[i].kind {
                Kind::Punct("(") => depth += 1,
                Kind::Punct(")") => depth = depth.saturating_sub(1),
                _ => {}
            }
            if depth == 0 {
                return i + 1 == self.before;
            }
        }
        false
    }

    /// Whether a name that is declared at `decl` can be seen at the word: every block around the declaration is still
    /// open, and the variable of a loop is used in its body or its key.
    pub(crate) fn sees(&self, decl: usize) -> bool {
        let Some(at) = self.tokens[..self.before].iter().position(|t| t.span.start == decl) else { return false };
        let blocks = |open: &[Open]| open.iter().filter(|o| !o.is_bracket()).cloned().collect::<Vec<Open>>();
        let (around, here) = (blocks(&self.open[at]), blocks(self.here()));
        if around.is_empty() || around.len() > here.len() {
            return false;
        }
        let same = around.iter().zip(&here).all(|(a, b)| a.at == b.at);
        let (inner, now) = (&around[around.len() - 1], &here[around.len() - 1]);
        same && (inner.by != "for" || now.by == "do" || (now.at..self.before).any(|i| self.is(i, "key")))
    }
}
