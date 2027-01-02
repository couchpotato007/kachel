//! Recursive-descent parser of SPEC section 4. After an error in a body the parser goes on (ADR 0087): it records the
//! error, puts an error node where it could not go on (`ExprKind::Error`, `Pattern::Error`) and continues with the next
//! statement, arm or entry. An unfinished head keeps what was read of it (`FnItem::unfinished`, `TypeKind::Error`), and the
//! body is parsed; only an item without a name is lost. The names in the text it skips are kept in `File::skipped`, so
//! the checker does not report their uses as undefined.

use crate::ast::*;
use crate::lexer::{color_rgba, duration_ms, int_value, length_px, lex, unescape, Kind, Token};
use crate::SyntaxError;
use std::collections::BTreeSet;
use std::ops::Range;

type PResult<T> = Result<T, SyntaxError>;

/// Keywords that open a block closed by `end` (counted while skipping during recovery). `while` and
/// `for` are not listed: their block is opened by `do`. `fn` is listed, except for function types (see
/// `is_fn_type_at`).
const OPENERS: &[&str] = &["fn", "if", "do", "match", "enum", "component"];
/// Keywords that start an item.
const ITEM_STARTS: &[&str] = &["fn", "component", "let", "pub", "local", "import", "type", "enum", "test"];

/// Parses one file whose node ids start at `first_id`. Returns the next free id.
pub(crate) fn parse(src: &str, first_id: u32) -> (File, Vec<SyntaxError>, u32) {
    let (tokens, mut errors) = lex(src);
    let toks: Vec<Token> =
        tokens.into_iter().filter(|t| !matches!(t.kind, Kind::LineComment | Kind::DocComment)).collect();
    let mut parser = Parser::new(src, toks, first_id);
    let file = parser.file();
    errors.append(&mut parser.errors);
    errors.sort_by_key(|e| e.span.start);
    (file, errors, parser.next_id)
}

/// Parses a type annotation on its own, as used for the signatures of intrinsics. The whole input
/// must be one type.
pub(crate) fn parse_type(src: &str) -> Result<TypeExpr, SyntaxError> {
    let (tokens, errors) = lex(src);
    if let Some(e) = errors.into_iter().next() {
        return Err(e);
    }
    let toks: Vec<Token> =
        tokens.into_iter().filter(|t| !matches!(t.kind, Kind::LineComment | Kind::DocComment)).collect();
    let mut parser = Parser::new(src, toks, 0);
    let ty = parser.type_expr()?;
    if let Some(e) = parser.errors.pop() {
        return Err(e);
    }
    if !parser.at_eof() {
        return Err(parser.unexpected("end of type"));
    }
    Ok(ty)
}

/// Parses the signature of an intrinsic: a function type, then an optional `where` clause (M1 ticket #11).
pub(crate) fn parse_signature(src: &str) -> Result<(TypeExpr, Vec<WhereConstraint>), SyntaxError> {
    let (tokens, errors) = lex(src);
    if let Some(e) = errors.into_iter().next() {
        return Err(e);
    }
    let toks: Vec<Token> =
        tokens.into_iter().filter(|t| !matches!(t.kind, Kind::LineComment | Kind::DocComment)).collect();
    let mut parser = Parser::new(src, toks, 0);
    let ty = parser.type_expr()?;
    let wheres = parser.where_clause()?;
    if let Some(e) = parser.errors.pop() {
        return Err(e);
    }
    if !parser.at_eof() {
        return Err(parser.unexpected("end of signature"));
    }
    Ok((ty, wheres))
}

struct Parser<'a> {
    src: &'a str,
    /// The tokens without comments; the last one is `Eof`.
    toks: Vec<Token>,
    pos: usize,
    next_id: u32,
    /// Blocks opened and not yet closed. Recovery uses it to know how many `end`s to skip.
    open: usize,
    /// Whether the parser is inside a function body, where `return` and `var` are allowed.
    in_fn: bool,
    /// The number of `while` loops around the current position, inside the current function.
    loop_depth: usize,
    /// End offset of the last consumed token.
    prev_end: usize,
    /// The syntax errors so far.
    errors: Vec<SyntaxError>,
    /// The number of errors, those included that are not reported because they follow from an earlier one.
    failures: usize,
    /// The token index of the last error: a second error at the same token says nothing new.
    error_pos: Option<usize>,
    /// Whether the current item has an error already: a missing `end` after it is not reported.
    item_failed: bool,
    /// Whether the parser is lost: the statement, arm or entry around it skips the rest of the line.
    lost: bool,
    /// The closing brackets that are missing at the current position, inside the current item.
    nest: Vec<&'static str>,
    /// The column of the first token of the current item.
    item_column: usize,
    /// The names in skipped text (`File::skipped`).
    skipped: BTreeSet<String>,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str, toks: Vec<Token>, next_id: u32) -> Parser<'a> {
        Parser {
            src,
            toks,
            pos: 0,
            next_id,
            open: 0,
            in_fn: false,
            loop_depth: 0,
            prev_end: 0,
            errors: Vec::new(),
            failures: 0,
            error_pos: None,
            item_failed: false,
            lost: false,
            nest: Vec::new(),
            item_column: 0,
            skipped: BTreeSet::new(),
        }
    }

    // ----- errors and going on ------------------------------------------------------------------

    /// Records an error. The parser knows how to go on.
    fn report(&mut self, error: SyntaxError) {
        self.failures += 1;
        // The lexer has reported an invalid token already.
        if self.error_pos != Some(self.pos) && !matches!(self.kind(), Kind::Invalid) {
            self.errors.push(error);
        }
        self.error_pos = Some(self.pos);
        self.item_failed = true;
    }

    /// Records an error after which the parser is lost, until a bracket closes or the statement is skipped.
    fn fail(&mut self, error: SyntaxError) {
        self.report(error);
        self.lost = true;
    }

    /// An error node at the current position that keeps the expressions `parts`.
    fn error_expr(&mut self, parts: Vec<Expr>) -> Expr {
        let at = self.prev_end;
        let span = match (parts.first(), parts.last()) {
            (Some(first), Some(last)) => first.span.start..last.span.end,
            _ => at..at,
        };
        let id = self.id();
        Expr { id, span, kind: ExprKind::Error(parts) }
    }

    /// An expression at whose end something else was expected: it can be unfinished, and so can its last operand. Both
    /// become parts of error nodes, so what they contain is checked, but not their types.
    fn doubt(&mut self, expr: Expr) -> Expr {
        let Expr { id, span, kind } = expr;
        let kind = match kind {
            ExprKind::Error(_) => return Expr { id, span, kind },
            ExprKind::Binary { op, op_span, lhs, rhs } => {
                ExprKind::Binary { op, op_span, lhs, rhs: Box::new(self.doubt(*rhs)) }
            }
            ExprKind::Unary { op, op_span, operand } => {
                ExprKind::Unary { op, op_span, operand: Box::new(self.doubt(*operand)) }
            }
            ExprKind::Motion { value, motion } => ExprKind::Motion { value, motion: Box::new(self.doubt(*motion)) },
            other => other,
        };
        self.error_expr(vec![Expr { id, span, kind }])
    }

    /// `doubt` for the last of `exprs`.
    fn doubt_last(&mut self, mut exprs: Vec<Expr>) -> Vec<Expr> {
        if let Some(last) = exprs.pop() {
            let last = self.doubt(last);
            exprs.push(last);
        }
        exprs
    }

    /// The column of the token `at`, in bytes from the start of its line.
    fn column(&self, at: usize) -> usize {
        let start = self.toks[at].span.start;
        start - self.src[..start].rfind('\n').map_or(0, |i| i + 1)
    }

    /// Whether the token `at` starts an item that cannot be a part of the body around it: a keyword of an item on a new
    /// line, not further to the right than the current item. A `let` can be a statement, so it does not count.
    fn is_item_start(&self, at: usize) -> bool {
        let starts = match &self.toks[at].kind {
            Kind::Keyword("fn") => matches!(self.toks.get(at + 1).map(|t| &t.kind), Some(Kind::Ident)),
            Kind::Keyword("let") => false,
            Kind::Keyword(k) => ITEM_STARTS.contains(k),
            _ => false,
        };
        starts && self.toks[at].newline_before && self.column(at) <= self.item_column
    }

    /// The token index after the tokens from `from` that a skip leaves out: up to a token for which `stop` holds outside
    /// of the brackets and blocks opened on the way. `None` if the end of the item comes first.
    fn scan(&self, from: usize, mut stop: impl FnMut(&Self, usize) -> bool) -> Option<usize> {
        let mut open: Vec<&str> = Vec::new();
        let mut at = from;
        loop {
            if matches!(self.toks[at].kind, Kind::Eof) || self.is_item_start(at) {
                return open.is_empty().then_some(at);
            }
            if open.is_empty() && stop(self, at) {
                return Some(at);
            }
            match &self.toks[at].kind {
                Kind::Punct("(") => open.push(")"),
                Kind::Punct("[") => open.push("]"),
                Kind::Punct("{") => open.push("}"),
                Kind::StrOpen => open.push("string"),
                Kind::Keyword("fn") if self.is_fn_type_at(at) => {}
                Kind::Keyword(k) if OPENERS.contains(k) => open.push("end"),
                Kind::Punct(p @ (")" | "]" | "}")) if open.last() == Some(p) => {
                    open.pop();
                }
                Kind::Keyword("end") if open.last() == Some(&"end") => {
                    open.pop();
                }
                Kind::StrClose if open.last() == Some(&"string") => {
                    open.pop();
                }
                _ => {}
            }
            at += 1;
        }
    }

    /// Leaves out the tokens up to `to`. Their names are kept.
    fn skip_to(&mut self, to: usize) {
        let from = self.pos;
        self.keep_names(from, to);
        if to > from {
            self.pos = to;
            self.prev_end = self.toks[to - 1].span.end;
        }
    }

    fn keep_names(&mut self, from: usize, to: usize) {
        for tok in &self.toks[from..to] {
            let text = &self.src[tok.span.clone()];
            match tok.kind {
                Kind::Ident => self.skipped.insert(text.to_string()),
                // The path of an `import` declares its last part.
                Kind::Str => self.skipped.insert(text.trim_matches('"').rsplit('/').next().unwrap_or(text).to_string()),
                _ => false,
            };
        }
    }

    /// Keeps the names of the `let`s, `state`s and `derived`s since `from` that stand at the column of the item: if an
    /// `end` is missing, they are items that the body swallowed.
    fn keep_lets(&mut self, from: usize) {
        for at in from + 1..self.pos {
            if matches!(self.toks[at].kind, Kind::Keyword("let" | "state" | "derived"))
                && self.toks[at].newline_before
                && self.column(at) <= self.item_column
            {
                self.keep_names(at + 1, at + 2);
            }
        }
    }

    /// Whether the token `at` ends the statement, arm or entry around it, wherever it stands.
    fn is_part_end(&self, at: usize) -> bool {
        match &self.toks[at].kind {
            Kind::Eof | Kind::StrMid | Kind::StrClose => true,
            Kind::Keyword("end" | "else" | "elseif") | Kind::Punct(";") => true,
            Kind::Punct(p @ (")" | "]" | "}")) => self.nest.contains(p) && !self.is_stray_closer(at),
            _ => false,
        }
    }

    /// Whether the closing bracket at `at` stands inside a block that ends later, as the first `)` of
    /// `f(fn(x) g(x)) end)`: the bracket is one too many, and the block goes on.
    fn is_stray_closer(&self, at: usize) -> bool {
        let end = self.scan(at + 1, |p, i| matches!(p.toks[i].kind, Kind::Keyword("end")));
        end.is_some_and(|i| {
            matches!(self.toks[i].kind, Kind::Keyword("end"))
                && matches!(self.toks[i + 1].kind, Kind::Punct(")" | "]" | "}" | ","))
        })
    }

    /// Skips the rest of the line, up to one of the tokens `stops` or the end of the part. With `force` at least one
    /// token is skipped. Brackets and blocks that open in the skipped text are skipped as a whole if they close.
    fn skip_line(&mut self, force: bool, stops: &[&str]) {
        let first = self.pos;
        let stop = |p: &Self, at: usize| {
            if at == first && force {
                return false;
            }
            p.toks[at].newline_before
                || p.is_part_end(at)
                || matches!(&p.toks[at].kind, Kind::Punct(k) | Kind::Keyword(k) if stops.contains(k))
        };
        let to = self.scan(first, stop).unwrap_or_else(|| {
            let from = if force { first + 1 } else { first };
            (from..self.toks.len()).find(|&at| stop(self, at) || self.is_item_start(at)).unwrap_or(self.toks.len() - 1)
        });
        self.skip_to(to);
    }

    /// The closing bracket `p`. If something else stands here, that is an error, and the text up to the bracket is
    /// skipped if the bracket comes in the same statement. Whether the bracket stood here.
    fn close(&mut self, p: &str) -> bool {
        if self.at_punct(p) {
            self.bump();
            self.lost = false;
            return true;
        }
        self.fail(self.unexpected(&format!("`{p}`")));
        let to = self.scan(self.pos, |s, at| {
            let tok = &s.toks[at];
            match &tok.kind {
                Kind::Punct(")" | "]" | "}" | ";") | Kind::StrMid | Kind::StrClose => true,
                Kind::Keyword("end" | "else" | "elseif") => true,
                Kind::Keyword("let" | "var" | "return") => tok.newline_before,
                _ => false,
            }
        });
        if let Some(to) = to.filter(|&to| matches!(&self.toks[to].kind, Kind::Punct(q) if *q == p)) {
            self.skip_to(to);
            self.bump();
            self.lost = false;
        }
        false
    }

    /// The keyword `kw` after a head (`then`, `do`). Without it the rest of the line is skipped up to it.
    fn head_kw(&mut self, kw: &str) {
        if !self.at_kw(kw) {
            self.fail(self.unexpected(&format!("`{kw}`")));
            self.skip_line(false, &[kw]);
        }
        if self.at_kw(kw) {
            self.bump();
        }
        self.lost = false;
    }

    /// A condition and the keyword `kw` after it. Without the keyword the condition can be unfinished, so it is a part of
    /// an error node: it is checked, but it need not be a `bool`.
    fn condition(&mut self, kw: &str) -> PResult<Expr> {
        let cond = self.head_expr(&[kw])?;
        let complete = self.at_kw(kw);
        self.head_kw(kw);
        Ok(if complete { cond } else { self.doubt(cond) })
    }

    /// The expression in a head, before one of the keywords `kws`. An unfinished one (`if x >`, `for x in`) takes the next
    /// line, or the `do` with its block, as its operand, and then the keyword is missing: the parser goes back to that
    /// place, and the expression is an error node.
    fn head_expr(&mut self, kws: &[&str]) -> PResult<Expr> {
        let first = self.pos;
        let expr = self.expr()?;
        let is_kw = |tok: &Token| matches!(tok.kind, Kind::Keyword(k) if kws.contains(&k));
        if is_kw(self.peek()) {
            return Ok(expr);
        }
        let mut depth = 0;
        let taken = (first..self.pos).find(|&at| {
            let tok = &self.toks[at];
            match tok.kind {
                Kind::Punct("(" | "[" | "{") | Kind::StrOpen => depth += 1,
                Kind::Punct(")" | "]" | "}") | Kind::StrClose => depth -= 1,
                _ => return depth == 0 && (tok.newline_before || is_kw(tok)),
            }
            false
        });
        let Some(at) = taken else { return Ok(expr) };
        let start = self.toks[at].span.start;
        self.pos = at;
        self.prev_end = self.toks[at - 1].span.end;
        self.errors.retain(|e| e.span.start < start);
        self.error_pos = self.error_pos.filter(|&pos| pos < at);
        self.fail(self.unexpected("expression"));
        Ok(self.error_expr(Vec::new()))
    }

    /// The `end` of the block `body`. Without it the block has an error node at its end: its value is not known.
    /// A missing `end` after another error of the item is not reported, because it can follow from that error.
    fn end_of(&mut self, body: &mut Block) {
        if !self.end_kw() {
            let node = self.error_expr(Vec::new());
            body.stmts.push(Stmt::Expr(node));
        }
    }

    /// The keyword `end`, and whether it stood here (see `end_of`).
    fn end_kw(&mut self) -> bool {
        if self.at_kw("end") {
            self.bump();
            self.lost = false;
            return true;
        }
        if self.item_failed {
            self.failures += 1;
            self.lost = true;
        } else {
            self.fail(self.unexpected("`end`"));
        }
        false
    }

    /// A pattern. After an error the text up to one of the tokens `stops` is skipped, and the pattern is an error node.
    fn pattern_or_error(&mut self, stops: &[&str]) -> Pattern {
        let (start, at) = (self.pos, self.peek().span.start);
        match self.pattern() {
            Ok(pattern) => pattern,
            Err(e) => {
                self.fail(e);
                self.keep_names(start, self.pos);
                self.skip_line(false, stops);
                self.lost = false;
                Pattern::Error { span: at..self.prev_end.max(at) }
            }
        }
    }

    /// An optional annotation. After an error the text up to one of the tokens `stops` is skipped, and there is no
    /// annotation: the type is open.
    fn type_or_none(&mut self, stops: &[&str]) -> Option<TypeExpr> {
        let start = self.pos;
        match self.opt_type() {
            Ok(ty) => ty,
            Err(e) => {
                self.fail(e);
                self.keep_names(start, self.pos);
                self.skip_line(false, stops);
                None
            }
        }
    }

    /// A type that must stand here. After an error it is an error node (`TypeKind::Error`), and the parser is lost.
    fn type_or_error(&mut self) -> TypeExpr {
        let start = self.pos;
        match self.type_expr() {
            Ok(ty) => ty,
            Err(e) => {
                self.fail_on_line(start, e, "type");
                self.keep_names(start, self.pos);
                TypeExpr { kind: TypeKind::Error, span: self.prev_end..self.prev_end }
            }
        }
    }

    /// An optional annotation in a head, `: type`. After an error its type is an error node.
    fn head_type(&mut self) -> Option<TypeExpr> {
        if !self.at_punct(":") {
            return None;
        }
        self.bump();
        if self.peek().newline_before {
            self.fail(self.unexpected("type"));
            return Some(TypeExpr { kind: TypeKind::Error, span: self.prev_end..self.prev_end });
        }
        Some(self.type_or_error())
    }

    /// Records the error `e` of text that began at the token `start`. If the error is on a later line, that line was
    /// taken for a part of the unfinished text: the parser goes back to its start and says that `expected` is missing.
    fn fail_on_line(&mut self, start: usize, e: SyntaxError, expected: &str) {
        let line = (start + 1..=self.pos).rev().find(|&at| self.toks[at].newline_before);
        let Some(at) = line.filter(|&at| at < self.pos) else { return self.fail(e) };
        self.pos = at;
        self.prev_end = self.toks[at - 1].span.end;
        let from = self.toks[at].span.start;
        self.errors.retain(|e| e.span.start < from);
        self.error_pos = self.error_pos.filter(|&pos| pos < at);
        self.fail(self.unexpected(expected));
    }

    /// The entries of a list in a head, after its opening bracket and up to `close` (or the `|` of a record type), which
    /// is left to the caller. `entry` reads one entry; the list is complete if it returns `true`. In an unfinished list
    /// the parser goes on with the next entry if `close` comes later in the head, else with the line after the list.
    fn head_list<T>(&mut self, close: &'static str, mut entry: impl FnMut(&mut Self) -> PResult<T>) -> (Vec<T>, bool) {
        let first = self.pos;
        let nest = self.nest.len();
        self.nest.push(close);
        let mut entries: Vec<(usize, T)> = Vec::new();
        let mut complete = true;
        while !self.at_punct(close) && !self.at_punct("|") {
            let start = self.pos;
            let error = match entry(self) {
                Ok(value) => {
                    entries.push((start, value));
                    if self.at_punct(",") {
                        self.bump();
                        self.lost = false;
                        continue;
                    }
                    if self.at_punct(close) || self.at_punct("|") {
                        break;
                    }
                    self.unexpected(&format!("`{close}`"))
                }
                Err(e) => e,
            };
            complete = false;
            let read = self.pos;
            if self.closes_later(close) {
                self.fail(error);
                if self.pos > start && self.peek().newline_before && matches!(self.kind(), Kind::Ident) {
                    // Only the comma is missing: the next entry stands on the next line.
                    continue;
                }
                self.keep_names(start, read);
                let end = |p: &Self, at: usize| matches!(p.toks[at].kind, Kind::Punct("," | ")" | "]" | "}"));
                let to = self.scan(self.pos, end).unwrap_or(self.pos);
                self.skip_to(to);
                if self.at_punct(",") {
                    self.bump();
                }
                continue;
            }
            self.fail_on_line(first, error, &format!("`{close}`"));
            entries.retain(|(at, _)| *at < self.pos);
            self.keep_names(start.min(self.pos), read.max(self.pos));
            self.skip_line(false, &[")", "]", "}"]);
            break;
        }
        self.lost = false;
        self.nest.truncate(nest);
        (entries.into_iter().map(|(_, value)| value).collect(), complete)
    }

    /// Whether the bracket `close` of the list around the current position comes before the text of a body.
    fn closes_later(&self, close: &str) -> bool {
        let to = self.scan(self.pos, |p, at| match p.toks[at].kind {
            Kind::Punct(")" | "]" | "}") => true,
            Kind::Keyword(k) => !OPENERS.contains(&k) && !matches!(k, "and" | "or" | "not" | "true" | "false"),
            _ => false,
        });
        to.is_some_and(|to| matches!(self.toks[to].kind, Kind::Punct(p) if p == close))
    }

    /// The closing bracket `p` of a list in a head, and whether it stood here. An incomplete list has its error already.
    fn close_head(&mut self, p: &str, complete: bool) -> bool {
        if self.at_punct(p) {
            self.bump();
            return complete;
        }
        if complete {
            self.fail(self.unexpected(&format!("`{p}`")));
            self.skip_line(false, &[p]);
            self.lost = false;
            if self.at_punct(p) {
                self.bump();
            }
        }
        false
    }

    /// The opening bracket `p` of a list that a head must have. Text before it on the line is skipped.
    fn open_head(&mut self, p: &str) -> (bool, bool) {
        let complete = self.at_punct(p);
        if !complete {
            self.fail(self.unexpected(&format!("`{p}`")));
            self.skip_line(false, &[p]);
            self.lost = false;
        }
        let open = self.at_punct(p) && !(self.peek().newline_before && !complete);
        if open {
            self.bump();
        }
        (open, complete)
    }

    /// `= value` of a declaration. Without the `=` the value is an error node, so the name is declared.
    fn value(&mut self) -> PResult<Expr> {
        if self.at_punct("=") {
            self.bump();
            self.lost = false;
            return self.expr();
        }
        self.fail(self.unexpected("`=`"));
        Ok(self.error_expr(Vec::new()))
    }

    // ----- items and recovery -------------------------------------------------------------------

    fn file(&mut self) -> File {
        let mut imports = Vec::new();
        let mut items = Vec::new();
        let mut tests = Vec::new();
        while !self.at_eof() {
            let start = self.pos;
            let open0 = self.open;
            let after_failure = self.item_failed;
            (self.item_failed, self.lost) = (false, false);
            self.nest.clear();
            self.item_column = self.column(start);
            let result = if self.at_kw("import") {
                self.import().map(|import| imports.push(import))
            } else if self.at_kw("test") {
                self.test_item().map(|test| tests.push(test))
            } else {
                self.item().map(|item| items.push(item))
            };
            if let Err(e) = result {
                // Text between two items after an error belongs to the item with the error.
                if !(after_failure && self.pos == start) {
                    self.report(e);
                }
                self.lost = true;
                self.item_failed = true;
                let head = |tok: &&Token| matches!(tok.kind, Kind::Keyword(k) if k != "import");
                let name = start + self.toks[start..].iter().take_while(head).count();
                if name > start && !matches!(self.toks[name].kind, Kind::Ident) {
                    // An item without its name: every unknown name can be the one that is missing.
                    self.skipped.insert(String::new());
                }
            }
            if self.lost {
                self.recover(open0, start);
                self.keep_names(start, self.pos);
            }
            if self.item_failed {
                self.keep_lets(start);
            }
            self.open = open0;
        }
        File { imports, items, tests, skipped: std::mem::take(&mut self.skipped) }
    }

    /// `test "name" block end`. The body is not a function: `return` and `var` are not allowed in it.
    fn test_item(&mut self) -> PResult<TestItem> {
        let start = self.bump().span.start;
        let tok = self.peek().clone();
        let (name, name_span) = if matches!(tok.kind, Kind::Str) {
            self.bump();
            (unescape(self.piece_text(&tok.span)), tok.span)
        } else {
            self.fail(self.unexpected("a plain string with the name of the test"));
            self.skip_line(false, &[]);
            (String::new(), self.prev_end..self.prev_end)
        };
        self.open += 1;
        self.in_fn = false;
        self.loop_depth = 0;
        let mut body = self.block();
        self.end_of(&mut body);
        self.open -= 1;
        Ok(TestItem { name, name_span, body, span: start..self.prev_end })
    }

    /// `import "path" [as name]`
    fn import(&mut self) -> PResult<Import> {
        let start = self.bump().span.start;
        let tok = self.peek().clone();
        if !matches!(tok.kind, Kind::Str) {
            return Err(self.unexpected("a plain string with the path of the package"));
        }
        self.bump();
        let path = unescape(self.piece_text(&tok.span));
        let alias = if self.at_kw("as") {
            self.bump();
            Some(self.ident()?)
        } else {
            None
        };
        Ok(Import { path, path_span: tok.span, alias, span: start..self.prev_end })
    }

    /// Skips to the next item start, or past the `end`s that close the blocks open at the error.
    /// Always consumes at least one token when the error did not happen at an item start.
    fn recover(&mut self, open0: usize, start: usize) {
        let mut need = self.open - open0;
        self.open = open0;
        let mut depth = 0usize;
        while !self.at_eof() {
            let kind = self.kind().clone();
            if self.pos > start && self.is_item_start(self.pos) {
                break;
            }
            if need == 0
                && depth == 0
                && self.pos > start
                && matches!(&kind, Kind::Keyword(k) if ITEM_STARTS.contains(k))
            {
                break;
            }
            let opens = match &kind {
                Kind::Keyword("fn") => !self.is_fn_type_at(self.pos),
                Kind::Keyword(k) => OPENERS.contains(k),
                _ => false,
            };
            self.bump();
            match kind {
                _ if opens => depth += 1,
                Kind::Keyword("end") => {
                    if depth > 0 {
                        depth -= 1;
                    } else if need > 0 {
                        need -= 1;
                        if need == 0 {
                            break;
                        }
                    } else {
                        break;
                    }
                }
                _ => {}
            }
        }
    }

    /// Whether the `fn` token at index `at` starts a function type (`fn(T, ...) -> R`). Such a type has no
    /// `end`, so recovery must not count it as an opener. A lambda is `fn(...)` followed by its return
    /// annotation (`:`) or its body, never by `->`.
    fn is_fn_type_at(&self, at: usize) -> bool {
        if !matches!(self.toks[at].kind, Kind::Keyword("fn")) {
            return false;
        }
        let mut i = at + 1;
        if !matches!(self.toks.get(i).map(|t| &t.kind), Some(Kind::Punct("("))) {
            return false;
        }
        let mut depth = 0usize;
        loop {
            match self.toks.get(i).map(|t| &t.kind) {
                None | Some(Kind::Eof) => return false,
                Some(Kind::Punct("(")) => depth += 1,
                Some(Kind::Punct(")")) => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                Some(_) => {}
            }
            i += 1;
        }
        matches!(self.toks.get(i + 1).map(|t| &t.kind), Some(Kind::Punct("->")))
    }

    fn item(&mut self) -> PResult<Item> {
        self.in_fn = false;
        self.loop_depth = 0;
        if self.at_kw("var") {
            return Err(SyntaxError {
                code: "E0106",
                message: "`var` outside a function body".into(),
                span: self.peek().span.clone(),
            });
        }
        let had_vis = self.at_kw("pub") || self.at_kw("local");
        let (vis, vis_span) = if self.at_kw("pub") {
            (Visibility::Pub, Some(self.bump().span))
        } else if self.at_kw("local") {
            (Visibility::Local, Some(self.bump().span))
        } else {
            (Visibility::Package, None)
        };
        if self.at_kw("fn") {
            self.fn_item(vis, vis_span).map(Item::Fn)
        } else if self.at_kw("component") {
            self.component_item(vis, vis_span).map(Item::Fn)
        } else if self.at_kw("let") {
            self.let_item(vis, vis_span).map(Item::Let)
        } else if self.at_kw("state") || self.at_kw("derived") {
            self.reactive_item(vis, vis_span).map(Item::Let)
        } else if self.at_kw("enum") {
            self.enum_item(vis, vis_span)
        } else if self.at_kw("type") {
            self.alias_item(vis, vis_span).map(Item::Alias)
        } else if had_vis {
            Err(self.unexpected("`fn`, `let`, `state`, `derived`, `enum` or `type`"))
        } else {
            let mut error = self.unexpected("item");
            if matches!(self.kind(), Kind::Ident) {
                error.message.push_str("; a call or an assignment goes into a function, such as `pub fn main()`");
            }
            Err(error)
        }
    }

    fn fn_item(&mut self, vis: Visibility, vis_span: Option<Range<usize>>) -> PResult<FnItem> {
        let start = self.bump().span.start;
        self.open += 1;
        let name = self.ident()?;
        let (mut params, mut complete) = self.params();
        let params_end = self.prev_end;
        let mut ret = self.head_type();
        if self.lost {
            self.skip_line(false, &["where"]);
        }
        let sig_end = self.prev_end;
        let start_where = self.pos;
        let where_clause = self.where_clause().unwrap_or_else(|e| {
            self.fail_on_line(start_where, e, "a constraint");
            self.skip_line(false, &[]);
            // A type variable can need a constraint that was not read, so the annotations say nothing.
            let types = params.iter_mut().filter_map(|p| p.ty.as_mut()).chain(ret.as_mut());
            types.for_each(|ty| ty.kind = TypeKind::Error);
            complete = false;
            Vec::new()
        });
        if !complete {
            self.skipped.insert(name.name.clone());
        }
        let saved = (self.in_fn, self.loop_depth);
        self.in_fn = true;
        self.loop_depth = 0;
        let mut body = self.block();
        (self.in_fn, self.loop_depth) = saved;
        self.end_of(&mut body);
        self.open -= 1;
        Ok(FnItem {
            vis,
            vis_span,
            name,
            params,
            params_end,
            ret,
            where_clause,
            sig_end,
            body,
            span: start..self.prev_end,
            component: None,
            unfinished: !complete,
        })
    }

    /// `component Name({props}: type) block end` (SPEC 4, 10.1). The props become one parameter, `<props>`, and the
    /// body starts with a `let` that binds each prop by name. The result is an `Element`.
    fn component_item(&mut self, vis: Visibility, vis_span: Option<Range<usize>>) -> PResult<FnItem> {
        let start = self.bump().span.start;
        self.open += 1;
        let name = self.ident()?;
        let (open, mut complete) = self.open_head("(");
        let mut props = Vec::new();
        let mut props_ty = None;
        if open {
            if self.at_punct("{") {
                self.bump();
                let nest = self.nest.len();
                self.nest.push(")");
                let (list, whole) = self.head_list("}", Self::prop_decl);
                props = list;
                complete &= self.close_head("}", whole);
                if complete || self.at_punct(":") {
                    props_ty = self.head_type();
                }
                self.nest.truncate(nest);
            }
            if self.lost {
                self.skip_line(false, &[")"]);
                self.lost = false;
            }
            complete = self.close_head(")", complete);
        }
        if !complete {
            self.skipped.insert(name.name.clone());
            props_ty = Some(TypeExpr { kind: TypeKind::Error, span: self.prev_end..self.prev_end });
        }
        let params_end = self.prev_end;
        let head = start..params_end;
        let saved = (self.in_fn, self.loop_depth);
        self.in_fn = true;
        self.loop_depth = 0;
        let mut body = self.block();
        (self.in_fn, self.loop_depth) = saved;
        if !props.is_empty() {
            let fields = props
                .iter()
                .map(|p| FieldPattern {
                    name: p.name.clone(),
                    pattern: Pattern::Bind { name: p.name.clone(), id: self.id() },
                })
                .collect();
            let value = Expr { id: self.id(), span: head.clone(), kind: ExprKind::Name(COMPONENT_PARAM.to_string()) };
            body.stmts.insert(
                0,
                Stmt::Let {
                    pattern: Pattern::Record { fields, span: head.clone() },
                    ty: None,
                    value,
                    span: head.clone(),
                },
            );
        }
        self.end_of(&mut body);
        self.open -= 1;
        let param = Param {
            name: Ident { name: COMPONENT_PARAM.to_string(), span: head.clone() },
            ty: props_ty,
            id: self.id(),
        };
        Ok(FnItem {
            vis,
            vis_span,
            name,
            params: vec![param],
            params_end,
            ret: Some(TypeExpr { kind: TypeKind::Element, span: head.clone() }),
            where_clause: Vec::new(),
            sig_end: params_end,
            body,
            span: start..self.prev_end,
            component: Some(ComponentSpec { props }),
            unfinished: !complete,
        })
    }

    /// `name` or `name = default`: a prop in the head of a component.
    fn prop_decl(&mut self) -> PResult<PropDecl> {
        let name = self.ident()?;
        let mut default = None;
        if self.at_punct("=") {
            self.bump();
            let first = self.pos;
            let value = self.expr().unwrap_or_else(|e| {
                self.fail(e);
                self.keep_names(first, self.pos);
                self.error_expr(Vec::new())
            });
            let ends = self.at_punct(",") || self.at_punct("}");
            default = Some(if ends { value } else { self.doubt(value) });
        }
        Ok(PropDecl { name, default })
    }

    /// `where constraint ("," constraint)*` after the return type of a function (SPEC 4). The class must be a
    /// constraint of SPEC 6.5 and the variable a lower-case name. Empty if there is no `where`.
    fn where_clause(&mut self) -> PResult<Vec<WhereConstraint>> {
        let mut out = Vec::new();
        if !self.at_kw("where") {
            return Ok(out);
        }
        self.bump();
        loop {
            let class = self.ident()?;
            if !matches!(class.name.as_str(), "num" | "eq" | "ord" | "hash" | "serde" | "show") {
                return Err(SyntaxError {
                    code: "E0101",
                    message: format!(
                        "expected a constraint (num, eq, ord, hash, serde or show), found `{}`",
                        class.name
                    ),
                    span: class.span.clone(),
                });
            }
            if self.peek().newline_before {
                return Err(self.unexpected("a type variable"));
            }
            let var = self.ident()?;
            if !var.name.starts_with(|c: char| c.is_ascii_lowercase()) {
                return Err(SyntaxError {
                    code: "E0101",
                    message: "a constraint applies to a lower-case type variable".into(),
                    span: var.span.clone(),
                });
            }
            let span = class.span.start..var.span.end;
            out.push(WhereConstraint { class, var, span });
            if self.at_punct(",") {
                self.bump();
            } else {
                break;
            }
        }
        Ok(out)
    }

    /// The optional parameters of an alias or an enum, `[a, b]`, and whether the list is complete.
    fn type_params(&mut self, lower: bool) -> (Vec<Ident>, bool) {
        if !self.at_punct("[") {
            return (Vec::new(), true);
        }
        self.bump();
        let (params, complete) = self.head_list("]", |p| {
            let param = p.ident()?;
            if lower && !param.name.starts_with(|c: char| c.is_ascii_lowercase()) {
                return Err(SyntaxError {
                    code: "E0101",
                    message: "a type parameter is a lower-case name".into(),
                    span: param.span.clone(),
                });
            }
            Ok(param)
        });
        let complete = self.close_head("]", complete);
        (params, complete)
    }

    /// `type Name[a, b] = type` (SPEC 4): a structural alias. The name is upper-case, the parameters lower-case.
    fn alias_item(&mut self, vis: Visibility, vis_span: Option<Range<usize>>) -> PResult<AliasItem> {
        let start = self.bump().span.start;
        if !self.upper_at(0) {
            return Err(self.unexpected("a type name starting with an upper-case letter"));
        }
        let name = self.ident()?;
        let (params, mut complete) = self.type_params(true);
        if self.at_punct("=") {
            self.bump();
        } else {
            if complete {
                self.fail(self.unexpected("`=`"));
            }
            self.skip_line(false, &["="]);
            if self.at_punct("=") {
                self.bump();
            } else {
                complete = false;
            }
        }
        self.lost = false;
        let unknown = TypeExpr { kind: TypeKind::Error, span: self.prev_end..self.prev_end };
        let body = if complete { self.type_or_error() } else { unknown };
        if self.lost || !complete {
            self.skip_line(false, &[]);
        }
        Ok(AliasItem { vis, vis_span, name, params, body, span: start..self.prev_end })
    }

    /// `enum Name[a, b] Variant(T, ...) ... end` (SPEC 4). At least one variant is required.
    fn enum_item(&mut self, vis: Visibility, vis_span: Option<Range<usize>>) -> PResult<Item> {
        let start = self.bump().span.start;
        self.open += 1;
        if !self.upper_at(0) {
            return Err(self.unexpected("an enum name starting with an upper-case letter"));
        }
        let name = self.ident()?;
        let (params, complete) = self.type_params(false);
        if !complete {
            self.skip_line(false, &[]);
        }
        let mut variants = Vec::new();
        while !self.at_kw("end") || variants.is_empty() {
            let first = self.pos;
            if self.at_eof() || self.is_item_start(first) || self.at_kw("end") {
                break;
            }
            match self.variant() {
                Ok((variant, true)) => variants.push(variant),
                // The fields of the variant are not known: it is not a variant, and its uses are not checked.
                Ok((_, false)) => self.keep_names(first, self.pos),
                Err(e) => {
                    self.fail(e);
                    self.skip_line(self.pos == first, &[]);
                    self.keep_names(first, self.pos);
                }
            }
        }
        if self.at_kw("end") && !variants.is_empty() {
            self.bump();
        } else if self.at_kw("end") {
            self.fail(self.unexpected("a variant name starting with an upper-case letter"));
            self.bump();
        } else {
            self.end_kw();
        }
        self.lost = false;
        self.open -= 1;
        let span = start..self.prev_end;
        if complete && !variants.is_empty() {
            return Ok(Item::Enum(EnumItem { vis, vis_span, name, params, variants, span }));
        }
        // Without its parameters or its variants the enum is a type that is not known, and so are its variants.
        self.skipped.extend(variants.into_iter().map(|v| v.name.name));
        let body = TypeExpr { kind: TypeKind::Error, span: self.prev_end..self.prev_end };
        Ok(Item::Alias(AliasItem { vis, vis_span, name, params, body, span }))
    }

    /// `Name` or `Name(field, name: type, ...)`: a variant of an enum, and whether its list of fields is complete.
    fn variant(&mut self) -> PResult<(Variant, bool)> {
        if !self.upper_at(0) {
            return Err(self.unexpected("a variant name starting with an upper-case letter"));
        }
        let name = self.ident()?;
        let start = name.span.start;
        let (mut fields, mut complete) = (Vec::new(), true);
        if self.at_punct("(") {
            self.bump();
            (fields, complete) = self.head_list(")", |p| {
                let mut name = None;
                if matches!(p.kind(), Kind::Ident) && matches!(p.kind_at(1), Kind::Punct(":")) {
                    name = Some(p.ident()?);
                    p.bump();
                }
                Ok(VariantField { name, ty: p.type_or_error() })
            });
            complete = self.close_head(")", complete);
        }
        Ok((Variant { name, fields, span: start..self.prev_end }, complete))
    }

    /// The parenthesised parameter list of a function or lambda, `(a, b: int, c: fn(int) -> int)`, and whether it is
    /// complete.
    fn params(&mut self) -> (Vec<Param>, bool) {
        let (open, complete) = self.open_head("(");
        if !open {
            return (Vec::new(), false);
        }
        let (params, whole) = self.head_list(")", |p| {
            let name = p.ident()?;
            let ty = p.head_type();
            let id = p.id();
            Ok(Param { name, ty, id })
        });
        let whole = self.close_head(")", whole);
        (params, complete && whole)
    }

    fn let_item(&mut self, vis: Visibility, vis_span: Option<Range<usize>>) -> PResult<LetItem> {
        let start = self.bump().span.start;
        let pattern = self.pattern()?;
        if !matches!(pattern, Pattern::Bind { .. } | Pattern::Wild { .. }) {
            return Err(SyntaxError {
                code: "E0101",
                message: "a top-level `let` binds one name: destructuring is not supported yet".into(),
                span: pattern.span(),
            });
        }
        let ty = self.type_or_none(&["="]);
        let value = self.value()?;
        Ok(LetItem { reactive: None, vis, vis_span, pattern, ty, value, span: start..self.prev_end })
    }

    /// `state name [: type] = value` or `derived name [: type] = value` at the top level (ADR 0090).
    fn reactive_item(&mut self, vis: Visibility, vis_span: Option<Range<usize>>) -> PResult<LetItem> {
        let (kind, start) = self.reactive_keyword();
        let name = self.ident()?;
        let pattern = Pattern::Bind { name, id: self.id() };
        let ty = self.type_or_none(&["="]);
        let value = self.value()?;
        Ok(LetItem { reactive: Some(kind), vis, vis_span, pattern, ty, value, span: start..self.prev_end })
    }

    /// Reads the keyword `state` or `derived`: its kind and where it starts.
    fn reactive_keyword(&mut self) -> (ReactiveKind, usize) {
        let kw = self.bump();
        let kind = if self.text(&kw.span) == "state" { ReactiveKind::State } else { ReactiveKind::Derived };
        (kind, kw.span.start)
    }

    // ----- types and patterns -------------------------------------------------------------------

    fn opt_type(&mut self) -> PResult<Option<TypeExpr>> {
        if self.at_punct(":") {
            self.bump();
            if self.peek().newline_before {
                return Err(self.unexpected("type"));
            }
            Ok(Some(self.type_expr()?))
        } else {
            Ok(None)
        }
    }

    fn type_expr(&mut self) -> PResult<TypeExpr> {
        let tok = self.peek().clone();
        match &tok.kind {
            // `type A =` before the next item.
            Kind::Keyword("fn") if self.is_item_start(self.pos) => Err(self.unexpected("type")),
            Kind::Ident => {
                let text = self.text(&tok.span);
                // The M2 built-in types have their names; a qualified name is a package's type.
                let unit_type = match text {
                    "Length" => Some(TypeKind::Length),
                    "Duration" => Some(TypeKind::Duration),
                    "Color" => Some(TypeKind::Color),
                    "Vec2" => Some(TypeKind::Vec(2)),
                    "Vec3" => Some(TypeKind::Vec(3)),
                    "Vec4" => Some(TypeKind::Vec(4)),
                    "Regex" => Some(TypeKind::Regex),
                    "Bytes" => Some(TypeKind::Bytes),
                    "Time" => Some(TypeKind::Time),
                    "Element" => Some(TypeKind::Element),
                    _ => None,
                };
                if let (Some(kind), false) = (unit_type, matches!(self.kind_at(1), Kind::Punct("."))) {
                    self.bump();
                    return Ok(TypeExpr { kind, span: tok.span });
                }
                if self.upper_at(0) || (matches!(self.kind_at(1), Kind::Punct(".")) && self.upper_at(2)) {
                    return self.named_type();
                }
                let kind = match text {
                    "int" => TypeKind::Int,
                    "float" => TypeKind::Float,
                    "bool" => TypeKind::Bool,
                    "string" => TypeKind::String,
                    _ if text.starts_with(|c: char| c.is_ascii_lowercase()) => TypeKind::Var(text.to_string()),
                    _ => return Err(self.unexpected("type")),
                };
                self.bump();
                Ok(TypeExpr { kind, span: tok.span })
            }
            Kind::Punct("(") => {
                self.bump();
                if self.at_punct(")") {
                    self.bump();
                    return Ok(TypeExpr { kind: TypeKind::Unit, span: tok.span.start..self.prev_end });
                }
                let mut items = vec![self.type_expr()?];
                self.expect_punct(",")?;
                loop {
                    if self.at_punct(")") {
                        break;
                    }
                    items.push(self.type_expr()?);
                    if self.at_punct(",") {
                        self.bump();
                    } else {
                        break;
                    }
                }
                self.expect_punct(")")?;
                Ok(TypeExpr { kind: TypeKind::Tuple(items), span: tok.span.start..self.prev_end })
            }
            Kind::Punct("{") => {
                self.bump();
                let (fields, complete) = self.head_list("}", |p| {
                    let name = p.ident()?;
                    p.expect_punct(":")?;
                    Ok(TypeField { name, ty: p.type_or_error() })
                });
                if !complete {
                    self.close_head("}", false);
                    return Ok(TypeExpr { kind: TypeKind::Error, span: tok.span.start..self.prev_end });
                }
                let mut row = None;
                if self.at_punct("|") {
                    self.bump();
                    let var = self.ident()?;
                    if !var.name.starts_with(|c: char| c.is_ascii_lowercase()) {
                        return Err(SyntaxError {
                            code: "E0101",
                            message: "a row variable is a lower-case name".into(),
                            span: var.span.clone(),
                        });
                    }
                    row = Some(var);
                }
                self.expect_punct("}")?;
                Ok(TypeExpr { kind: TypeKind::Record { fields, row }, span: tok.span.start..self.prev_end })
            }
            Kind::Punct("[") => {
                self.bump();
                let item = self.type_expr()?;
                self.expect_punct("]")?;
                Ok(TypeExpr { kind: TypeKind::Array(Box::new(item)), span: tok.span.start..self.prev_end })
            }
            Kind::Keyword("fn") => {
                self.bump();
                self.expect_punct("(")?;
                let mut params = Vec::new();
                if !self.at_punct(")") {
                    loop {
                        params.push(self.type_expr()?);
                        if self.at_punct(",") {
                            self.bump();
                            if self.at_punct(")") {
                                break;
                            }
                        } else {
                            break;
                        }
                    }
                }
                self.expect_punct(")")?;
                self.expect_punct("->")?;
                let ret = self.type_expr()?;
                Ok(TypeExpr { kind: TypeKind::Fn(params, Box::new(ret)), span: tok.span.start..self.prev_end })
            }
            _ => Err(self.unexpected("type")),
        }
    }

    /// `Name[args]` or `pkg.Name[args]`: an enum type in an annotation (SPEC 4).
    fn named_type(&mut self) -> PResult<TypeExpr> {
        let start = self.peek().span.start;
        let first = self.ident()?;
        let (qual, name) = if self.at_punct(".") && self.upper_at(1) {
            self.bump();
            (Some(first), self.ident()?)
        } else {
            (None, first)
        };
        let mut args = Vec::new();
        if self.at_punct("[") {
            self.bump();
            loop {
                if self.at_punct("]") {
                    break;
                }
                args.push(self.type_expr()?);
                if self.at_punct(",") {
                    self.bump();
                } else {
                    break;
                }
            }
            self.expect_punct("]")?;
        }
        Ok(TypeExpr { kind: TypeKind::Named { qual, name, args }, span: start..self.prev_end })
    }

    /// `_`, a name, a literal, `(p, q, ...)`, `{x, y = p}` or a variant (SPEC 4). `(p)` is not a pattern:
    /// a tuple needs a comma. A float literal is E0404.
    fn pattern(&mut self) -> PResult<Pattern> {
        if self.upper_at(0) || (matches!(self.kind(), Kind::Ident) && matches!(self.kind_at(1), Kind::Punct("."))) {
            return self.variant_pattern();
        }
        // A negative integer literal (`-1`) is a pattern too; the minus and the digits make one literal.
        if self.at_punct("-") && matches!(self.kind_at(1), Kind::Int) {
            let start = self.bump().span.start;
            let tok = self.bump();
            let value = LitValue::Int(-int_value(self.text(&tok.span)).unwrap_or(0));
            return Ok(Pattern::Lit { value, span: start..tok.span.end });
        }
        let tok = self.peek().clone();
        let literal = match &tok.kind {
            Kind::Int => Some(LitValue::Int(int_value(self.text(&tok.span)).unwrap_or(0))),
            Kind::Str => Some(LitValue::Str(unescape(self.piece_text(&tok.span)))),
            Kind::Keyword("true") => Some(LitValue::Bool(true)),
            Kind::Keyword("false") => Some(LitValue::Bool(false)),
            Kind::Float => {
                return Err(SyntaxError {
                    code: "E0404",
                    message: "float literals cannot be patterns".into(),
                    span: tok.span.clone(),
                })
            }
            Kind::Length | Kind::Duration | Kind::Color => {
                return Err(SyntaxError {
                    code: "E0404",
                    message: "unit and color literals cannot be patterns".into(),
                    span: tok.span.clone(),
                })
            }
            _ => None,
        };
        if let Some(value) = literal {
            self.bump();
            return Ok(Pattern::Lit { value, span: tok.span.start..self.prev_end });
        }
        self.pattern_structure()
    }

    /// `Name`, `Name(p, ...)`, `Enum.Name(...)` or `pkg.Name(...)`: an enum variant pattern.
    fn variant_pattern(&mut self) -> PResult<Pattern> {
        let start = self.peek().span.start;
        let first = self.ident()?;
        let (qual, name) = if self.at_punct(".") {
            self.bump();
            (Some(first), self.ident()?)
        } else {
            (None, first)
        };
        if !name.name.starts_with(|c: char| c.is_ascii_uppercase()) {
            return Err(SyntaxError {
                code: "E0101",
                message: format!("expected a variant name, found `{}`", name.name),
                span: name.span,
            });
        }
        let id = self.id();
        let mut args = Vec::new();
        if self.at_punct("(") {
            self.bump();
            loop {
                if self.at_punct(")") {
                    break;
                }
                args.push(self.pattern()?);
                if self.at_punct(",") {
                    self.bump();
                } else {
                    break;
                }
            }
            self.expect_punct(")")?;
        }
        Ok(Pattern::Variant { qual, name, args, id, span: start..self.prev_end })
    }

    /// The tuple, record or name patterns, which the literal and variant forms do not cover.
    fn pattern_structure(&mut self) -> PResult<Pattern> {
        if self.at_punct("(") {
            let start = self.bump().span.start;
            let mut items = vec![self.pattern()?];
            self.expect_punct(",")?;
            loop {
                if self.at_punct(")") {
                    break;
                }
                items.push(self.pattern()?);
                if self.at_punct(",") {
                    self.bump();
                } else {
                    break;
                }
            }
            let close = self.expect_punct(")")?;
            return Ok(Pattern::Tuple { items, span: start..close.end });
        }
        if self.at_punct("{") {
            let start = self.bump().span.start;
            let mut fields = Vec::new();
            loop {
                if self.at_punct("}") {
                    break;
                }
                let name = self.ident()?;
                let pattern = if self.at_punct("=") {
                    self.bump();
                    self.pattern()?
                } else {
                    self.name_pattern(name.clone())
                };
                fields.push(FieldPattern { name, pattern });
                if self.at_punct(",") {
                    self.bump();
                } else {
                    break;
                }
            }
            let close = self.expect_punct("}")?;
            return Ok(Pattern::Record { fields, span: start..close.end });
        }
        let name = self.ident()?;
        Ok(self.name_pattern(name))
    }

    /// The pattern of a name: `_` matches anything, any other name binds the value.
    fn name_pattern(&mut self, name: Ident) -> Pattern {
        if name.name == "_" {
            Pattern::Wild { span: name.span }
        } else {
            let id = self.id();
            Pattern::Bind { name, id }
        }
    }

    // ----- blocks and statements ----------------------------------------------------------------

    /// Statements up to (not including) the `end`, `elseif` or `else` that ends the block. A statement with an error is
    /// followed by the next line. If the last statement has one, the block ends with an error node, because the value of
    /// the block is not known.
    fn block(&mut self) -> Block {
        let start = self.peek().span.start;
        let id = self.id();
        let mut stmts = Vec::new();
        let mut value_unknown = false;
        loop {
            if self.at_punct(";") {
                self.bump();
                continue;
            }
            if self.is_part_end(self.pos) || self.is_item_start(self.pos) {
                break;
            }
            let (first, failures, open, nest) = (self.pos, self.failures, self.open, self.nest.len());
            self.lost = false;
            let stmt = match self.stmt() {
                Ok(stmt) => stmt,
                Err(e) => {
                    self.fail(e);
                    self.keep_names(first, self.pos);
                    Stmt::Expr(self.error_expr(Vec::new()))
                }
            };
            self.open = open;
            self.nest.truncate(nest);
            let parsed = self.pos;
            if self.lost {
                self.skip_line(self.pos == first, &[]);
                if self.pos > first && matches!(self.toks[self.pos - 1].kind, Kind::Punct(",")) {
                    // A line that ends with a comma belongs to a list whose bracket closed too early: what follows is
                    // not a statement, up to the end of the block.
                    let end = |p: &Self, at: usize| p.is_part_end(at) && !matches!(p.toks[at].kind, Kind::Punct(";"));
                    if let Some(to) = self.scan(self.pos, end) {
                        self.skip_to(to);
                    }
                }
            }
            value_unknown = self.failures != failures && (self.pos != parsed || !matches!(stmt, Stmt::Expr(_)));
            stmts.push(stmt);
        }
        self.lost = false;
        if value_unknown {
            let node = self.error_expr(Vec::new());
            stmts.push(Stmt::Expr(node));
        }
        let span = if stmts.is_empty() { start..start } else { start..self.prev_end };
        Block { id, stmts, span }
    }

    fn stmt(&mut self) -> PResult<Stmt> {
        if self.at_kw("let") {
            self.let_stmt()
        } else if self.at_kw("var") {
            self.var_stmt()
        } else if self.at_kw("state") || self.at_kw("derived") {
            self.reactive_stmt()
        } else if self.at_kw("return") {
            self.return_stmt()
        } else if self.at_kw("break") || self.at_kw("continue") {
            Ok(self.jump_stmt())
        } else {
            let e = self.expr()?;
            if self.at_assign_op() {
                self.assign_stmt(e)
            } else {
                Ok(Stmt::Expr(e))
            }
        }
    }

    fn let_stmt(&mut self) -> PResult<Stmt> {
        let start = self.bump().span.start;
        let pattern = self.pattern_or_error(&["=", ":"]);
        let ty = self.type_or_none(&["="]);
        let value = self.value()?;
        Ok(Stmt::Let { pattern, ty, value, span: start..self.prev_end })
    }

    /// `state name [: type] = value` or `derived name [: type] = value`. Where it may appear is sema's business.
    fn reactive_stmt(&mut self) -> PResult<Stmt> {
        let (kind, start) = self.reactive_keyword();
        let Some(name) = self.name_or_none() else { return self.nameless(start) };
        let id = self.id();
        let ty = self.type_or_none(&["="]);
        let value = self.value()?;
        Ok(Stmt::Reactive { kind, name, id, ty, value, span: start..self.prev_end })
    }

    /// The name of a `var`, `state` or `derived`. Without it the text up to the `=` is skipped.
    fn name_or_none(&mut self) -> Option<Ident> {
        if matches!(self.kind(), Kind::Ident) {
            return self.ident().ok();
        }
        self.fail(self.unexpected("identifier"));
        self.skip_line(false, &["=", ":"]);
        self.lost = false;
        None
    }

    /// The rest of a declaration without its name: a `let` whose pattern is an error node.
    fn nameless(&mut self, start: usize) -> PResult<Stmt> {
        let at = self.prev_end;
        let ty = self.type_or_none(&["="]);
        let value = self.value()?;
        Ok(Stmt::Let { pattern: Pattern::Error { span: at..at }, ty, value, span: start..self.prev_end })
    }

    fn var_stmt(&mut self) -> PResult<Stmt> {
        let kw = self.peek().span.clone();
        if !self.in_fn {
            self.report(SyntaxError { code: "E0106", message: "`var` outside a function body".into(), span: kw });
        }
        let start = self.bump().span.start;
        let Some(name) = self.name_or_none() else { return self.nameless(start) };
        let id = self.id();
        let ty = self.type_or_none(&["="]);
        let value = self.value()?;
        Ok(Stmt::Var { name, id, ty, value, span: start..self.prev_end })
    }

    /// `break` and `continue`, which are only allowed inside a `while` loop.
    fn jump_stmt(&mut self) -> Stmt {
        let kw = self.peek().span.clone();
        let word = self.text(&kw);
        let outside = self.loop_depth == 0;
        if outside {
            self.report(SyntaxError { code: "E0105", message: format!("`{word}` outside a loop"), span: kw.clone() });
        }
        self.bump();
        match word {
            _ if outside => Stmt::Expr(self.error_expr(Vec::new())),
            "break" => Stmt::Break { span: kw },
            _ => Stmt::Continue { span: kw },
        }
    }

    fn at_assign_op(&self) -> bool {
        matches!(self.kind(), Kind::Punct("=" | "+=" | "-=" | "*=" | "/="))
    }

    /// The rest of an assignment whose target expression `target` has been parsed. The target is a place:
    /// a name, or fields and indexes below a name (SPEC 4). Sema checks that the root is a `var`.
    fn assign_stmt(&mut self, target: Expr) -> PResult<Stmt> {
        let (op, op_span) = {
            let tok = self.bump();
            let op = match self.text(&tok.span) {
                "=" => AssignOp::Set,
                "+=" => AssignOp::Compound(BinOp::Add),
                "-=" => AssignOp::Compound(BinOp::Sub),
                "*=" => AssignOp::Compound(BinOp::Mul),
                _ => AssignOp::Compound(BinOp::Div),
            };
            (op, tok.span)
        };
        if !is_place(&target) {
            if !matches!(target.kind, ExprKind::Error(_)) {
                self.report(SyntaxError {
                    code: "E0101",
                    message: "expected a variable before the assignment operator".into(),
                    span: target.span.clone(),
                });
            }
            let value = self.expr()?;
            return Ok(Stmt::Expr(self.error_expr(vec![target, value])));
        }
        let value = self.expr()?;
        Ok(Stmt::Assign { span: target.span.start..self.prev_end, target, op, op_span, value })
    }

    fn return_stmt(&mut self) -> PResult<Stmt> {
        let kw = self.peek().span.clone();
        let outside = !self.in_fn;
        if outside {
            self.report(SyntaxError {
                code: "E0101",
                message: "expected expression, found `return` outside a function".into(),
                span: kw.clone(),
            });
        }
        self.bump();
        let value = if self.can_start_expr() { Some(self.expr()?) } else { None };
        if outside {
            return Ok(Stmt::Expr(self.error_expr(value.into_iter().collect())));
        }
        Ok(Stmt::Return { value, span: kw.start..self.prev_end })
    }

    fn can_start_expr(&self) -> bool {
        match self.kind() {
            Kind::Int
            | Kind::Float
            | Kind::Length
            | Kind::Duration
            | Kind::Color
            | Kind::Str
            | Kind::StrOpen
            | Kind::Ident
            | Kind::Invalid => true,
            Kind::Keyword(k) => {
                matches!(*k, "true" | "false" | "not" | "try" | "if" | "do" | "while" | "for" | "fn" | "match")
            }
            Kind::Punct(p) => matches!(*p, "(" | "-" | "{" | "["),
            _ => false,
        }
    }

    // ----- expressions --------------------------------------------------------------------------

    /// `motion_expr = pipe_expr ("~" pipe_expr)*`, the lowest precedence (M6, ADR 0077). The checker allows only one `~`, as
    /// the value of a property of an element (E0327).
    fn expr(&mut self) -> PResult<Expr> {
        let mut lhs = self.pipe_expr()?;
        while self.at_punct("~") {
            self.bump();
            let rhs = self.pipe_expr()?;
            let span = lhs.span.start..rhs.span.end;
            let id = self.id();
            lhs = Expr { id, span, kind: ExprKind::Motion { value: Box::new(lhs), motion: Box::new(rhs) } };
        }
        Ok(lhs)
    }

    /// `pipe_expr = or_expr ("|>" or_expr)*`, left-associative (SPEC 4).
    fn pipe_expr(&mut self) -> PResult<Expr> {
        let mut lhs = self.or_expr()?;
        while self.at_punct("|>") {
            self.bump();
            let rhs_start = self.pos;
            let rhs = self.or_expr()?;
            let parenthesised = self.is_parenthesised(rhs_start, self.pos);
            lhs = self.pipe(lhs, rhs, parenthesised);
        }
        Ok(lhs)
    }

    /// Whether the tokens `start..end` are exactly one parenthesised group `( ... )`.
    fn is_parenthesised(&self, start: usize, end: usize) -> bool {
        if end <= start || !matches!(self.toks[start].kind, Kind::Punct("(")) {
            return false;
        }
        let mut depth = 0usize;
        for (i, tok) in self.toks.iter().enumerate().take(end).skip(start) {
            match &tok.kind {
                Kind::Punct("(") => depth += 1,
                Kind::Punct(")") => {
                    depth -= 1;
                    if depth == 0 {
                        return i + 1 == end;
                    }
                }
                _ => {}
            }
        }
        false
    }

    /// `lhs |> rhs` is a call: `f(a)` on the right becomes `f(lhs, a)`, any other expression `e` becomes `e(lhs)`.
    /// A parenthesised call is not a call for this rule: `x |> (f(a))` is `(f(a))(x)`.
    /// The call keeps the node of the right-hand call, so the callee and the arguments keep their spans: a
    /// mismatch of the piped value points at `lhs`, a wrong callee at the right stage.
    fn pipe(&mut self, lhs: Expr, rhs: Expr, parenthesised: bool) -> Expr {
        let span = lhs.span.start..rhs.span.end;
        let Expr { id, span: rhs_span, kind } = rhs;
        match kind {
            ExprKind::Call { callee, mut args } if !parenthesised => {
                args.insert(0, lhs);
                Expr { id, span, kind: ExprKind::Call { callee, args } }
            }
            kind => {
                let callee = Expr { id, span: rhs_span, kind };
                let call = self.id();
                Expr { id: call, span, kind: ExprKind::Call { callee: Box::new(callee), args: vec![lhs] } }
            }
        }
    }

    fn or_expr(&mut self) -> PResult<Expr> {
        let mut lhs = self.and_expr()?;
        while self.at_kw("or") {
            let op = self.bump().span;
            let rhs = self.and_expr()?;
            lhs = self.binary(BinOp::Or, op, lhs, rhs);
        }
        Ok(lhs)
    }

    fn and_expr(&mut self) -> PResult<Expr> {
        let mut lhs = self.cmp_expr()?;
        while self.at_kw("and") {
            let op = self.bump().span;
            let rhs = self.cmp_expr()?;
            lhs = self.binary(BinOp::And, op, lhs, rhs);
        }
        Ok(lhs)
    }

    /// Non-associative: `a < b < c` leaves the second `<` for the caller, which reports it.
    fn cmp_expr(&mut self) -> PResult<Expr> {
        let lhs = self.cat_expr()?;
        let op = match self.kind() {
            Kind::Punct("==") => BinOp::Eq,
            Kind::Punct("!=") => BinOp::Ne,
            Kind::Punct("<") => BinOp::Lt,
            Kind::Punct("<=") => BinOp::Le,
            Kind::Punct(">") => BinOp::Gt,
            Kind::Punct(">=") => BinOp::Ge,
            _ => return Ok(lhs),
        };
        let op_span = self.bump().span;
        let rhs = self.cat_expr()?;
        Ok(self.binary(op, op_span, lhs, rhs))
    }

    /// `..` is string concatenation, right-associative, below the arithmetic operators.
    fn cat_expr(&mut self) -> PResult<Expr> {
        let lhs = self.add_expr()?;
        if self.at_punct("..") {
            let op_span = self.bump().span;
            let rhs = self.cat_expr()?;
            return Ok(self.binary(BinOp::Concat, op_span, lhs, rhs));
        }
        Ok(lhs)
    }

    fn add_expr(&mut self) -> PResult<Expr> {
        let mut lhs = self.mul_expr()?;
        loop {
            // A `-` that starts a line begins a new statement or arm (ADR 0013, amendment), not a subtraction.
            let op = match self.kind() {
                Kind::Punct("+") => BinOp::Add,
                Kind::Punct("-") if !self.toks[self.pos].newline_before => BinOp::Sub,
                _ => break,
            };
            let op_span = self.bump().span;
            let rhs = self.mul_expr()?;
            lhs = self.binary(op, op_span, lhs, rhs);
        }
        Ok(lhs)
    }

    fn mul_expr(&mut self) -> PResult<Expr> {
        let mut lhs = self.unary()?;
        loop {
            let op = match self.kind() {
                Kind::Punct("*") => BinOp::Mul,
                Kind::Punct("/") => BinOp::Div,
                Kind::Punct("%") => BinOp::Rem,
                _ => break,
            };
            let op_span = self.bump().span;
            let rhs = self.unary()?;
            lhs = self.binary(op, op_span, lhs, rhs);
        }
        Ok(lhs)
    }

    fn unary(&mut self) -> PResult<Expr> {
        if self.at_kw("try") {
            let op_span = self.bump().span;
            let operand = self.unary()?;
            let span = op_span.start..operand.span.end;
            let id = self.id();
            return Ok(Expr { id, span, kind: ExprKind::Try { op_span, operand: Box::new(operand) } });
        }
        let op = if self.at_punct("-") {
            UnOp::Neg
        } else if self.at_kw("not") {
            UnOp::Not
        } else {
            return self.postfix();
        };
        let op_span = self.bump().span;
        let operand = self.unary()?;
        let span = op_span.start..operand.span.end;
        let id = self.id();
        Ok(Expr { id, span, kind: ExprKind::Unary { op, op_span, operand: Box::new(operand) } })
    }

    fn postfix(&mut self) -> PResult<Expr> {
        let mut e = self.primary()?;
        loop {
            if self.at_punct(".") {
                let dot = self.bump().span;
                let name = self.member_name(dot);
                let span = e.span.start..name.span.end;
                let id = self.id();
                e = Expr { id, span, kind: ExprKind::Member { base: Box::new(e), name } };
                continue;
            }
            // A `[` or `(` that starts a line begins a new statement or arm (ADR 0013), not an index or a call.
            if self.at_punct("[") && !self.toks[self.pos].newline_before {
                self.bump();
                self.nest.push("]");
                let index = self.expr()?;
                self.nest.pop();
                let index = if self.at_punct("]") { index } else { self.doubt(index) };
                self.close("]");
                let span = e.span.start..self.prev_end;
                let id = self.id();
                e = Expr { id, span, kind: ExprKind::Index { base: Box::new(e), index: Box::new(index) } };
                continue;
            }
            if !self.at_punct("(") || self.toks[self.pos].newline_before {
                break;
            }
            self.bump();
            self.nest.push(")");
            let mut args = Vec::new();
            if !self.at_punct(")") {
                loop {
                    args.push(self.expr()?);
                    if self.at_punct(",") {
                        self.bump();
                        if self.at_punct(")") {
                            break;
                        }
                    } else {
                        break;
                    }
                }
            }
            self.nest.pop();
            if !self.at_punct(")") {
                args = self.doubt_last(args);
            }
            if !self.close(")") {
                // More arguments can be missing.
                let node = self.error_expr(Vec::new());
                args.push(node);
            }
            let span = e.span.start..self.prev_end;
            let id = self.id();
            e = Expr { id, span, kind: ExprKind::Call { callee: Box::new(e), args } };
        }
        Ok(e)
    }

    /// The name after a `.`, which must stand on the line of the `.` (ADR 0087): else the first name of the next line
    /// would complete an unfinished `math.`. Without a name it is empty, and the base is kept.
    fn member_name(&mut self, dot: Range<usize>) -> Ident {
        if matches!(self.kind(), Kind::Ident) {
            if !self.toks[self.pos].newline_before {
                let tok = self.bump();
                return Ident { name: self.text(&tok.span).to_string(), span: tok.span };
            }
            self.fail(SyntaxError {
                code: "E0101",
                message: "expected a name after `.` on the same line".into(),
                span: dot.clone(),
            });
        } else {
            self.fail(self.unexpected("identifier"));
        }
        Ident { name: String::new(), span: dot.end..dot.end }
    }

    fn primary(&mut self) -> PResult<Expr> {
        if self.is_item_start(self.pos) {
            self.fail(self.unexpected("expression"));
            return Ok(self.error_expr(Vec::new()));
        }
        let tok = self.peek().clone();
        let kind = match &tok.kind {
            Kind::Int => {
                self.bump();
                ExprKind::Int(int_value(self.text(&tok.span)).unwrap_or(0))
            }
            Kind::Float => {
                self.bump();
                let text = self.text(&tok.span).replace('_', "");
                ExprKind::Float(text.parse().unwrap_or(0.0))
            }
            Kind::Length => {
                self.bump();
                ExprKind::Length(length_px(self.text(&tok.span)).unwrap_or(0.0))
            }
            Kind::Duration => {
                self.bump();
                ExprKind::Duration(duration_ms(self.text(&tok.span)).unwrap_or(0))
            }
            Kind::Color => {
                self.bump();
                ExprKind::Color(color_rgba(self.text(&tok.span)).unwrap_or([0, 0, 0, 0xff]))
            }
            Kind::Str => {
                self.bump();
                ExprKind::Str(vec![StrPart::Text(unescape(self.piece_text(&tok.span)))])
            }
            Kind::StrOpen => self.interpolated_string()?,
            Kind::Ident if self.upper_at(0) && matches!(self.kind_at(1), Kind::Punct("{")) => {
                let name = self.ident()?;
                self.bump();
                let entries = self.element_entries()?;
                ExprKind::Element { qual: None, name, entries }
            }
            Kind::Ident
                if !self.upper_at(0)
                    && matches!(self.kind_at(1), Kind::Punct("."))
                    && self.upper_at(2)
                    && matches!(self.kind_at(3), Kind::Punct("{")) =>
            {
                let qual = self.ident()?;
                self.bump();
                let name = self.ident()?;
                self.bump();
                let entries = self.element_entries()?;
                ExprKind::Element { qual: Some(qual), name, entries }
            }
            Kind::Ident => {
                self.bump();
                ExprKind::Name(self.text(&tok.span).to_string())
            }
            Kind::Keyword("true") => {
                self.bump();
                ExprKind::Bool(true)
            }
            Kind::Keyword("false") => {
                self.bump();
                ExprKind::Bool(false)
            }
            Kind::Keyword("if") => return self.if_expr(),
            Kind::Keyword("match") => return self.match_expr(),
            Kind::Keyword("fn") => self.lambda()?,
            Kind::Keyword("while") => {
                self.bump();
                self.open += 1;
                let cond = self.condition("do")?;
                self.loop_depth += 1;
                let mut body = self.block();
                self.loop_depth -= 1;
                self.end_of(&mut body);
                self.open -= 1;
                ExprKind::While { cond: Box::new(cond), body }
            }
            Kind::Keyword("do") => {
                self.bump();
                self.open += 1;
                let mut block = self.block();
                self.end_of(&mut block);
                self.open -= 1;
                ExprKind::Block(block)
            }
            Kind::Punct("(") => {
                self.bump();
                if self.at_punct(")") {
                    self.bump();
                    ExprKind::Unit
                } else {
                    self.nest.push(")");
                    let first = self.expr()?;
                    if !self.at_punct(",") {
                        self.nest.pop();
                        let first = if self.at_punct(")") { first } else { self.doubt(first) };
                        self.close(")");
                        return Ok(first);
                    }
                    let mut items = vec![first];
                    while self.at_punct(",") {
                        self.bump();
                        if self.at_punct(")") {
                            break;
                        }
                        items.push(self.expr()?);
                    }
                    self.nest.pop();
                    if self.close(")") {
                        ExprKind::Tuple(items)
                    } else {
                        ExprKind::Error(items)
                    }
                }
            }
            Kind::Punct("{") => self.brace_expr()?,
            Kind::Punct("[") => {
                self.bump();
                self.nest.push("]");
                let mut items = Vec::new();
                while !self.at_punct("]") {
                    items.push(self.expr()?);
                    if self.at_punct(",") {
                        self.bump();
                    } else {
                        break;
                    }
                }
                self.nest.pop();
                if !self.at_punct("]") {
                    items = self.doubt_last(items);
                }
                self.close("]");
                ExprKind::Array(items)
            }
            Kind::Keyword("for") => {
                self.bump();
                self.open += 1;
                let pattern = self.pattern_or_error(&["in", "do"]);
                let iter = self.in_expr()?;
                self.head_kw("do");
                self.loop_depth += 1;
                let mut body = self.block();
                self.loop_depth -= 1;
                self.end_of(&mut body);
                self.open -= 1;
                ExprKind::For { pattern, iter: Box::new(iter), body }
            }
            Kind::Invalid => {
                // The lexer has reported it.
                self.fail(self.unexpected("expression"));
                self.bump();
                ExprKind::Error(Vec::new())
            }
            _ => {
                self.fail(self.unexpected("expression"));
                return Ok(self.error_expr(Vec::new()));
            }
        };
        let id = self.id();
        Ok(Expr { id, span: tok.span.start..self.prev_end, kind })
    }

    /// A record literal or a record update, at `{`: `{}`, `{x = a, y}` or `{base with x = a}`.
    fn brace_expr(&mut self) -> PResult<ExprKind> {
        self.bump();
        if self.at_punct("}") {
            self.bump();
            return Ok(ExprKind::Record(Vec::new()));
        }
        let literal = matches!(self.kind(), Kind::Ident) && matches!(self.kind_at(1), Kind::Punct("=" | "," | "}"));
        self.nest.push("}");
        if literal {
            let (fields, complete) = self.field_inits()?;
            return Ok(if complete { ExprKind::Record(fields) } else { ExprKind::Error(values_of(fields)) });
        }
        let start = self.pos;
        let base = self.expr()?;
        if !self.at_kw("with") {
            self.fail(self.unexpected("`with`"));
            self.nest.pop();
            // A lone name can be a field that is not finished: it is not checked.
            let parts = if matches!(base.kind, ExprKind::Name(_)) {
                self.keep_names(start, self.pos);
                Vec::new()
            } else {
                vec![base]
            };
            self.close("}");
            return Ok(ExprKind::Error(parts));
        }
        self.bump();
        let (fields, complete) = self.field_inits()?;
        if complete {
            return Ok(ExprKind::RecordUpdate { base: Box::new(base), fields });
        }
        let mut parts = vec![base];
        parts.extend(values_of(fields));
        Ok(ExprKind::Error(parts))
    }

    /// `in iter` of a `for`. Without the `in` the iterable is an error node.
    fn in_expr(&mut self) -> PResult<Expr> {
        if !self.at_kw("in") {
            self.fail(self.unexpected("`in`"));
            self.skip_line(false, &["in", "do"]);
            if !self.at_kw("in") {
                return Ok(self.error_expr(Vec::new()));
            }
        }
        self.bump();
        self.lost = false;
        self.head_expr(&["do", "key"])
    }

    /// The entries of an element, up to and including the closing `}` (SPEC 10.1). At the top level a bare name is a
    /// property or a child (sema decides); in control flow it is a child.
    fn element_entries(&mut self) -> PResult<Vec<ElementEntry>> {
        self.nest.push("}");
        let mut entries = self.entries(false);
        self.nest.pop();
        if !self.at_punct("}") {
            if let Some(entry) = entries.pop() {
                let entry = self.doubt_entry(entry);
                entries.push(entry);
            }
        }
        if !self.close("}") {
            entries.push(self.error_entry());
        }
        Ok(entries)
    }

    /// An error node as an entry: the element can lack more properties and children.
    fn error_entry(&mut self) -> ElementEntry {
        ElementEntry::Child(self.error_expr(Vec::new()))
    }

    /// Entries separated by commas, up to a token that ends them (not consumed): `}`, `end`, `elseif` or `else`.
    /// `nested` is true inside control flow, where a property is E0113. An entry with an error is followed by the next
    /// comma or line.
    fn entries(&mut self, nested: bool) -> Vec<ElementEntry> {
        let mut entries = Vec::new();
        while !(self.at_punct("}") || self.is_part_end(self.pos) || self.is_item_start(self.pos)) {
            let (first, open, nest) = (self.pos, self.open, self.nest.len());
            self.lost = false;
            match self.entry(nested) {
                Ok(entry) => entries.push(entry),
                Err(e) => {
                    self.fail(e);
                    self.keep_names(first, self.pos);
                    entries.push(self.error_entry());
                }
            }
            self.open = open;
            self.nest.truncate(nest);
            if self.at_punct(",") {
                self.bump();
                continue;
            }
            if self.at_punct("}") || self.is_part_end(self.pos) {
                break;
            }
            // A comma is missing. On a new line the next entry follows, else the rest of this one is lost.
            if let Some(entry) = entries.pop() {
                let entry = self.doubt_entry(entry);
                entries.push(entry);
            }
            self.fail(self.unexpected(if nested { "`end`" } else { "`}`" }));
            if self.pos == first || !self.toks[self.pos].newline_before {
                entries.push(self.error_entry());
                self.skip_line(self.pos == first, &[",", "}"]);
                if self.at_punct(",") {
                    self.bump();
                }
            }
        }
        self.lost = false;
        entries
    }

    /// `doubt` for an entry before a missing comma. On a new line another entry follows, and only a lone name is
    /// unfinished: it can be a property without its value.
    fn doubt_entry(&mut self, entry: ElementEntry) -> ElementEntry {
        let ends = self.toks[self.pos].newline_before;
        match entry {
            ElementEntry::Bare(e) => ElementEntry::Child(self.doubt(e)),
            ElementEntry::Child(e) if !ends || matches!(e.kind, ExprKind::Name(_)) => {
                ElementEntry::Child(self.doubt(e))
            }
            ElementEntry::Prop(field) if !ends => {
                let value = self.doubt(field.value);
                ElementEntry::Prop(FieldInit { value, ..field })
            }
            other => other,
        }
    }

    /// One entry: a property, a bare name, a child, or `if`, `for` or `match` (SPEC 4).
    fn entry(&mut self, nested: bool) -> PResult<ElementEntry> {
        if self.at_kw("if") {
            return self.if_entry();
        }
        if self.at_kw("for") {
            return self.for_entry();
        }
        if self.at_kw("match") {
            return self.match_entry();
        }
        if matches!(self.kind(), Kind::Ident) && matches!(self.kind_at(1), Kind::Punct("=")) {
            if nested {
                self.report(SyntaxError {
                    code: "E0113",
                    message: "a property is not allowed inside `if`, `for` or `match` in an element".into(),
                    span: self.peek().span.clone(),
                });
            }
            let name = self.ident()?;
            self.bump();
            let value = self.expr()?;
            if nested {
                return Ok(ElementEntry::Child(self.error_expr(vec![value])));
            }
            return Ok(ElementEntry::Prop(FieldInit { name, value }));
        }
        let expr = self.expr()?;
        if !nested && matches!(expr.kind, ExprKind::Name(_)) {
            return Ok(ElementEntry::Bare(expr));
        }
        Ok(ElementEntry::Child(expr))
    }

    /// `if cond then entries (elseif cond then entries)* [else entries] end` as an element entry.
    fn if_entry(&mut self) -> PResult<ElementEntry> {
        self.bump();
        self.open += 1;
        let cond = self.condition("then")?;
        let mut branches = vec![(cond, self.entries(true))];
        let mut otherwise = None;
        loop {
            if self.at_kw("elseif") {
                self.bump();
                let cond = self.condition("then")?;
                branches.push((cond, self.entries(true)));
            } else if self.at_kw("else") {
                self.bump();
                otherwise = Some(self.entries(true));
                break;
            } else {
                break;
            }
        }
        self.end_kw();
        self.open -= 1;
        Ok(ElementEntry::If { branches, otherwise })
    }

    /// `for pattern in iter key key do entries end` as an element entry. The key is required (E0112).
    fn for_entry(&mut self) -> PResult<ElementEntry> {
        self.bump();
        self.open += 1;
        let pattern = self.pattern_or_error(&["in", "do"]);
        let iter = self.in_expr()?;
        let key = if self.at_kw("key") {
            self.bump();
            self.expr()?
        } else {
            let error = SyntaxError {
                code: "E0112",
                message: "a `for` in an element needs a key: add `key <expr>` before `do`".into(),
                span: self.peek().span.clone(),
            };
            self.report(error);
            self.error_expr(Vec::new())
        };
        self.head_kw("do");
        let body = self.entries(true);
        self.end_kw();
        self.open -= 1;
        Ok(ElementEntry::For { pattern, iter: Box::new(iter), key: Box::new(key), body })
    }

    /// `match scrutinee (pattern [if guard] => entry)+ end` as an element entry.
    fn match_entry(&mut self) -> PResult<ElementEntry> {
        self.bump();
        self.open += 1;
        let scrutinee = self.expr()?;
        let mut arms = Vec::new();
        while self.at_arm(arms.is_empty()) {
            let (pattern, guard) = self.arm_head()?;
            let body = self.arm_body(|p| p.entry(true))?.unwrap_or_else(|| self.error_entry());
            arms.push(ElementArm { pattern, guard, body });
            self.after_arm();
        }
        if !self.end_kw() {
            // More arms can be missing.
            let at = self.prev_end;
            let body = self.error_entry();
            arms.push(ElementArm { pattern: Pattern::Error { span: at..at }, guard: None, body });
        }
        self.open -= 1;
        Ok(ElementEntry::Match { scrutinee: Box::new(scrutinee), arms })
    }

    /// The fields of a record, up to and including the closing `}`. A field is `name = value` or
    /// `name` alone; at least one field is required. A trailing comma is allowed.
    /// Whether all of it was read comes with the fields.
    fn field_inits(&mut self) -> PResult<(Vec<FieldInit>, bool)> {
        let mut fields = Vec::new();
        let mut complete = true;
        loop {
            if !matches!(self.kind(), Kind::Ident) {
                self.fail(self.unexpected("identifier"));
                complete = false;
                break;
            }
            let name = self.ident()?;
            let value = if self.at_punct("=") {
                self.bump();
                self.expr()?
            } else {
                let id = self.id();
                Expr { id, span: name.span.clone(), kind: ExprKind::Name(name.name.clone()) }
            };
            let ends = self.at_punct(",") || self.at_punct("}");
            let value = if ends { value } else { self.doubt(value) };
            fields.push(FieldInit { name, value });
            if self.at_punct(",") {
                self.bump();
                if self.at_punct("}") {
                    break;
                }
            } else {
                break;
            }
        }
        self.nest.pop();
        complete &= self.close("}");
        Ok((fields, complete))
    }

    /// `fn(params) [: type] block end`, the lambda form of SPEC section 4. Like a function body, its
    /// block allows `return` and `var`, and no `break` outside a loop inside it.
    fn lambda(&mut self) -> PResult<ExprKind> {
        let start = self.bump().span.start;
        self.open += 1;
        let mut complete = true;
        if matches!(self.kind(), Kind::Ident) {
            // A named function inside a body: it is read as a lambda, and its name is not known.
            self.fail(self.unexpected("`(`"));
            self.skip_to(self.pos + 1);
            complete = false;
        }
        let (params, whole) = self.params();
        complete &= whole;
        let ret = self.type_or_none(&[]);
        let saved = (self.in_fn, self.loop_depth);
        self.in_fn = true;
        self.loop_depth = 0;
        let mut body = self.block();
        (self.in_fn, self.loop_depth) = saved;
        self.end_of(&mut body);
        self.open -= 1;
        let lambda = ExprKind::Lambda { params, ret, body };
        if complete {
            return Ok(lambda);
        }
        // The number of parameters is not known, so the function has no type.
        let id = self.id();
        Ok(ExprKind::Error(vec![Expr { id, span: start..self.prev_end, kind: lambda }]))
    }

    /// A string with interpolations. The tokens are `StrOpen expr StrMid expr ... StrClose`; the
    /// pieces between them are text, and the `}` that ends each expression is part of the next piece.
    fn interpolated_string(&mut self) -> PResult<ExprKind> {
        let mut parts = Vec::new();
        let mut piece = self.bump();
        loop {
            parts.push(StrPart::Text(unescape(self.piece_text(&piece.span))));
            if piece.kind == Kind::StrClose {
                break;
            }
            let e = self.expr()?;
            parts.push(StrPart::Expr(e));
            let next = self.peek().clone();
            match next.kind {
                Kind::StrMid | Kind::StrClose => piece = self.bump(),
                // The lexer already reported the unterminated string.
                Kind::Invalid => {
                    self.bump();
                    break;
                }
                _ => {
                    self.fail(self.unexpected("`}`"));
                    let end = |p: &Self, at: usize| matches!(p.toks[at].kind, Kind::StrMid | Kind::StrClose);
                    match self.scan(self.pos, end) {
                        Some(to) if end(self, to) => {
                            self.skip_to(to);
                            self.lost = false;
                            piece = self.bump();
                        }
                        _ => break,
                    }
                }
            }
        }
        Ok(ExprKind::Str(parts))
    }

    /// The text of a string piece without its delimiters: the leading `"` or `}` and the trailing
    /// `"` or `{`. A piece the lexer reported as unterminated has no trailing delimiter.
    fn piece_text(&self, span: &Range<usize>) -> &'a str {
        let text = self.text(span);
        let end =
            if text.len() > 1 && (text.ends_with('"') || text.ends_with('{')) { text.len() - 1 } else { text.len() };
        &text[1..end]
    }

    /// `if c then b {elseif c then b} [else b] end`. Each `elseif` becomes a nested `If`.
    /// `match scrutinee arm+ end` (SPEC 4). Each arm is `pattern [if guard] => expr`.
    fn match_expr(&mut self) -> PResult<Expr> {
        let kw = self.bump().span;
        self.open += 1;
        let scrutinee = self.expr()?;
        let mut arms = Vec::new();
        while self.at_arm(arms.is_empty()) {
            let start = self.peek().span.start;
            let (pattern, guard) = self.arm_head()?;
            let body = self.arm_body(Self::expr)?.unwrap_or_else(|| self.error_expr(Vec::new()));
            arms.push(Arm { pattern, guard, body, span: start..self.prev_end });
            self.after_arm();
        }
        if !self.end_kw() {
            // More arms can be missing.
            let at = self.prev_end;
            let body = self.error_expr(Vec::new());
            arms.push(Arm { pattern: Pattern::Error { span: at..at }, guard: None, body, span: at..at });
        }
        self.open -= 1;
        let id = self.id();
        let kind = ExprKind::Match { scrutinee: Box::new(scrutinee), arms };
        Ok(Expr { id, span: kw.start..self.prev_end, kind })
    }

    /// Whether another arm of a `match` follows. `first` is true before the first arm: a `match` without an arm is an
    /// error, and gets an arm with an error node.
    fn at_arm(&self, first: bool) -> bool {
        if self.is_item_start(self.pos) {
            return false;
        }
        (first && self.at_kw("end")) || !self.is_part_end(self.pos)
    }

    /// `pattern [if guard] =>` of an arm.
    fn arm_head(&mut self) -> PResult<(Pattern, Option<Expr>)> {
        self.lost = false;
        let first = self.pos;
        let pattern = self.pattern_or_error(&["=>", "if"]);
        let guard = if self.at_kw("if") {
            self.bump();
            Some(self.expr()?)
        } else {
            None
        };
        if self.at_punct("=>") {
            self.bump();
            self.lost = false;
        } else {
            self.fail(self.unexpected("`=>`"));
            if self.pos == first && !self.is_part_end(first) {
                self.skip_line(true, &[]);
            }
        }
        Ok((pattern, guard))
    }

    /// The body of an arm, or `None` after an error. If the body is missing, `parse` reads the head of the next arm:
    /// a `=>` or `if` after it tells so, and the parser goes back.
    fn arm_body<T>(&mut self, parse: impl FnOnce(&mut Self) -> PResult<T>) -> PResult<Option<T>> {
        if self.lost && self.toks[self.pos].newline_before {
            return Ok(None);
        }
        let first = self.pos;
        let before = (self.prev_end, self.errors.len(), self.error_pos, self.item_failed, self.lost);
        let body = parse(self)?;
        if !self.lost && self.at_assign_op() && !self.toks[self.pos].newline_before {
            let span = self.peek().span.clone();
            let message = "an assignment is no arm body; write it in `do ... end`".into();
            self.fail(SyntaxError { code: "E0101", message, span });
            return Ok(None);
        }
        if self.pos == first || !(self.at_punct("=>") || self.at_kw("if")) {
            return Ok(Some(body));
        }
        self.pos = first;
        self.errors.truncate(before.1);
        (self.prev_end, _, self.error_pos, self.item_failed, self.lost) = before;
        self.fail(self.unexpected("expression"));
        Ok(None)
    }

    /// Goes on with the next arm after an error.
    fn after_arm(&mut self) {
        if self.lost {
            self.skip_line(false, &[]);
            self.lost = false;
        }
    }

    fn if_expr(&mut self) -> PResult<Expr> {
        let kw = self.bump().span;
        self.open += 1;
        let mut branches = Vec::new();
        let cond = self.condition("then")?;
        let then = self.block();
        branches.push((kw.clone(), cond, then));
        let mut els: Option<Block> = None;
        loop {
            if self.at_kw("elseif") {
                let kw2 = self.bump().span;
                let cond = self.condition("then")?;
                let block = self.block();
                branches.push((kw2, cond, block));
            } else if self.at_kw("else") {
                self.bump();
                els = Some(self.block());
                break;
            } else {
                break;
            }
        }
        // Without the `end`, more branches can be missing.
        let last = els.as_mut().unwrap_or(&mut branches.last_mut().expect("an if has at least one branch").2);
        self.end_of(last);
        self.open -= 1;
        let end = self.prev_end;

        let mut acc: Option<Box<Expr>> = els.map(|block| {
            let id = self.id();
            Box::new(Expr { id, span: block.span.clone(), kind: ExprKind::Block(block) })
        });
        for (kw, cond, then) in branches.into_iter().rev() {
            let id = self.id();
            let node = Expr {
                id,
                span: kw.start..end,
                kind: ExprKind::If { kw_span: kw, cond: Box::new(cond), then, els: acc.take() },
            };
            acc = Some(Box::new(node));
        }
        Ok(*acc.expect("an if has at least one branch"))
    }

    fn binary(&mut self, op: BinOp, op_span: Range<usize>, lhs: Expr, rhs: Expr) -> Expr {
        let span = lhs.span.start..rhs.span.end;
        let id = self.id();
        Expr { id, span, kind: ExprKind::Binary { op, op_span, lhs: Box::new(lhs), rhs: Box::new(rhs) } }
    }

    // ----- token helpers ------------------------------------------------------------------------

    fn peek(&self) -> &Token {
        &self.toks[self.pos]
    }

    fn kind(&self) -> &Kind {
        &self.toks[self.pos].kind
    }

    /// Whether the token `offset` places after the current one is a name that starts with an upper-case letter.
    fn upper_at(&self, offset: usize) -> bool {
        let index = (self.pos + offset).min(self.toks.len() - 1);
        let tok = &self.toks[index];
        matches!(tok.kind, Kind::Ident) && self.text(&tok.span).starts_with(|c: char| c.is_ascii_uppercase())
    }

    fn at_eof(&self) -> bool {
        matches!(self.kind(), Kind::Eof)
    }

    /// The kind of the token `offset` places after the current one (the end of file at the end).
    fn kind_at(&self, offset: usize) -> &Kind {
        let index = (self.pos + offset).min(self.toks.len() - 1);
        &self.toks[index].kind
    }

    fn at_kw(&self, kw: &str) -> bool {
        matches!(self.kind(), Kind::Keyword(k) if *k == kw)
    }

    fn at_punct(&self, p: &str) -> bool {
        matches!(self.kind(), Kind::Punct(q) if *q == p)
    }

    /// Consumes the current token (the end of file is never consumed).
    fn bump(&mut self) -> Token {
        let tok = self.toks[self.pos].clone();
        if !matches!(tok.kind, Kind::Eof) {
            self.pos += 1;
        }
        self.prev_end = tok.span.end;
        tok
    }

    fn text(&self, span: &Range<usize>) -> &'a str {
        &self.src[span.clone()]
    }

    fn id(&mut self) -> NodeId {
        let id = NodeId(self.next_id);
        self.next_id += 1;
        id
    }

    fn describe(&self, tok: &Token) -> String {
        match &tok.kind {
            Kind::Eof => "end of file".into(),
            Kind::Ident => format!("identifier `{}`", self.text(&tok.span)),
            Kind::Int => format!("integer `{}`", self.text(&tok.span)),
            Kind::Float => format!("float `{}`", self.text(&tok.span)),
            Kind::Length => format!("length `{}`", self.text(&tok.span)),
            Kind::Duration => format!("duration `{}`", self.text(&tok.span)),
            Kind::Color => format!("color `{}`", self.text(&tok.span)),
            Kind::Str | Kind::StrOpen | Kind::StrMid | Kind::StrClose => "string".into(),
            Kind::Keyword(k) | Kind::Punct(k) => format!("`{k}`"),
            Kind::Invalid => "invalid token".into(),
            Kind::LineComment | Kind::DocComment => "comment".into(),
        }
    }

    fn unexpected(&self, expected: &str) -> SyntaxError {
        let tok = self.peek();
        SyntaxError {
            code: "E0101",
            message: format!("expected {expected}, found {}", self.describe(tok)),
            span: tok.span.clone(),
        }
    }

    fn expect_punct(&mut self, p: &str) -> PResult<Range<usize>> {
        if self.at_punct(p) {
            Ok(self.bump().span)
        } else {
            Err(self.unexpected(&format!("`{p}`")))
        }
    }

    fn ident(&mut self) -> PResult<Ident> {
        if matches!(self.kind(), Kind::Ident) {
            let tok = self.bump();
            let name = self.text(&tok.span).to_string();
            Ok(Ident { name, span: tok.span })
        } else {
            Err(self.unexpected("identifier"))
        }
    }
}

/// The values of record fields.
fn values_of(fields: Vec<FieldInit>) -> Vec<Expr> {
    fields.into_iter().map(|f| f.value).collect()
}

/// Whether an expression is a place that can be assigned to: a name, or a field or index below a name.
fn is_place(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Name(_) => true,
        ExprKind::Member { base, .. } | ExprKind::Index { base, .. } => is_place(base),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use crate::ast::Item;
    use crate::parse;

    /// The names of the functions of the file, in order.
    fn fn_names(src: &str) -> Vec<String> {
        let (file, _, _) = parse(src);
        let names = file.items.iter().filter_map(|item| match item {
            Item::Fn(f) => Some(f.name.name.clone()),
            _ => None,
        });
        names.collect()
    }

    #[test]
    fn package_state_without_a_value_is_one_error_and_the_next_item_is_read() {
        // A top-level `state` without `=` (ADR 0090): one error, and the function after it is still read.
        let (_, errors, _) = parse("state x\nfn f() 1 end\n");
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(fn_names("state x\nfn f() 1 end\n"), ["f"]);
    }

    #[test]
    fn package_state_without_a_name_is_one_error_and_the_next_item_is_read() {
        let (_, errors, _) = parse("state = 1\nfn f() 1 end\n");
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(fn_names("state = 1\nfn f() 1 end\n"), ["f"]);
    }

    #[test]
    fn a_visible_package_state_without_a_name_is_one_error_and_the_next_item_is_read() {
        let (_, errors, _) = parse("pub state\nfn f() 1 end\n");
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(fn_names("pub state\nfn f() 1 end\n"), ["f"]);
    }

    #[test]
    fn a_visibility_before_a_number_lists_state_and_derived_as_expected_words() {
        let (_, errors, _) = parse("pub 1\n");
        assert_eq!(errors.len(), 1, "{errors:?}");
        let message = &errors[0].message;
        assert!(message.contains("`state`") && message.contains("`derived`"), "{message}");
    }
}
