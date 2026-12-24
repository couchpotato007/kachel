//! `kachel query complete` and the completion of `kachel lsp` (M9): the names that can stand at a position. The context is
//! read from the tokens before the position, because the text there is unfinished and its tree has an error node
//! (ADR 0087). The names, their types and their docs come from the analysis, as for the other queries.

use crate::nodes::{visit_item, visit_test, Node};
use crate::query::{import_name, FileRef, Query, Target};
use crate::{Builtin, CheckedPackage};
use kachel_std::PRELUDE_PATH;
use kachel_syntax::ast::{ElementEntry, ExprKind, Item, Pattern, Stmt, Visibility};
use kachel_syntax::{lex, Kind, Token};
use serde::Serialize;
use std::collections::HashSet;
use std::ops::Range;

/// A name that can stand at the position. `kind` is one of `local`, `param`, `fn`, `component`, `let`, `enum`, `variant`,
/// `type`, `package`, `function` (built in), `element` (built in) and `keyword`. `signature` is what `hover` shows for the
/// name, on one line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Completion {
    pub name: String,
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
}

/// The built-in elements (SPEC 10.1).
const ELEMENTS: [&str; 6] = ["Text", "Row", "Column", "Box", "Popup", "Panel"];
/// The built-in types.
const TYPES: [&str; 15] = [
    "int", "float", "bool", "string", "Length", "Duration", "Color", "Vec2", "Vec3", "Vec4", "Regex", "Time",
    "Element", "Map", "Range",
];
/// The keywords that start an item.
const ITEM_KEYWORDS: [&str; 9] = ["fn", "component", "let", "enum", "type", "pub", "local", "import", "test"];
/// The keywords that start an expression.
const VALUE_KEYWORDS: [&str; 7] = ["if", "match", "fn", "true", "false", "not", "try"];

/// What can stand at the position.
enum Context {
    Nothing,
    Keywords(Vec<&'static str>),
    Type,
    /// After `name.`: the contents of the package or the enum of that name.
    Member(String, bool),
    /// A value, with the keywords that can stand there besides the names.
    Value(Vec<&'static str>),
}

/// A block or a bracket that is open at a token: its keyword or bracket, and the index of the token that opened it. The
/// `do` of a loop takes the place of its `for` or `while`, and `else` that of the branch before it.
#[derive(Clone, PartialEq)]
struct Open {
    by: &'static str,
    at: usize,
}

impl Open {
    fn is_bracket(&self) -> bool {
        matches!(self.by, "(" | "[" | "{" | "string")
    }
}

/// The tokens of a file before a position.
struct Cursor {
    tokens: Vec<Token>,
    text: String,
    /// The number of tokens that end before the word at the position.
    before: usize,
    /// The start of the word at the position.
    word: usize,
    /// What is open before each token, up to the word.
    open: Vec<Vec<Open>>,
}

impl Cursor {
    /// `None` inside a comment, a string or a number, where no name can stand.
    fn new(text: &str, offset: usize) -> Option<Cursor> {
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
        let mut cursor = Cursor { tokens, text: text.to_string(), before, word, open: Vec::new() };
        cursor.open = cursor.nesting();
        Some(cursor)
    }

    fn text(&self, at: usize) -> &str {
        &self.text[self.tokens[at].span.clone()]
    }

    fn is(&self, at: usize, what: &str) -> bool {
        matches!(self.tokens[at].kind, Kind::Punct(k) | Kind::Keyword(k) if k == what)
    }

    /// Whether a new line starts between the token before the word and the word.
    fn at_line_start(&self) -> bool {
        self.before == 0 || self.text[self.tokens[self.before - 1].span.end..self.word].contains('\n')
    }

    /// What is open before each token. An item at the start of a line closes everything, so that a missing `end` above
    /// does not matter.
    fn nesting(&self) -> Vec<Vec<Open>> {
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
    fn is_fn_type(&self, at: usize) -> bool {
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
    fn here(&self) -> &[Open] {
        self.open.last().expect("the nesting has an entry for the word")
    }

    /// Whether a type stands before the token `at`, seen from the tokens to its left.
    fn is_type_place(&self, at: usize) -> bool {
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
    fn is_in_head(&self) -> bool {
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

    fn context(&self) -> Context {
        let here = self.here();
        let block = here.iter().rev().find(|o| !o.is_bracket());
        let in_bracket = here.last().is_some_and(Open::is_bracket);
        let line_start = self.at_line_start();
        let prev = self.before.checked_sub(1).map(|at| &self.tokens[at].kind);
        // The name after a dot is on its line (ADR 0013).
        if let (Some(Kind::Punct(".")), false) = (prev, line_start) {
            // `a.b.` has a value before its dot, not a package.
            let base = self.before.checked_sub(2).filter(|&at| self.tokens[at].kind == Kind::Ident);
            let base = base.filter(|&at| at == 0 || !self.is(at - 1, ".") || self.tokens[at].newline_before);
            return match base {
                Some(at) => Context::Member(self.text(at).to_string(), self.is_type_place(at)),
                None => Context::Nothing,
            };
        }
        match prev {
            Some(Kind::Keyword("pub" | "local")) => {
                return Context::Keywords(vec!["fn", "component", "let", "enum", "type"])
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
                _ => {}
            }
            return Context::Keywords(keywords);
        }
        if line_start && !in_bracket {
            let continues = matches!(prev, Some(Kind::Punct(p)) if !matches!(*p, ")" | "]" | "}" | "."));
            if continues {
                return Context::Value(VALUE_KEYWORDS.to_vec());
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
        // The entries of an element.
        if here.last().is_some_and(|o| o.by == "{" && o.at > 0 && self.tokens[o.at - 1].kind == Kind::Ident) {
            keywords.push("for");
        }
        Context::Value(keywords)
    }

    /// Whether the bracket before the word closes the list in the head of the function whose keyword is at `at`.
    fn closes_head(&self, at: usize) -> bool {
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
    fn sees(&self, decl: usize) -> bool {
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

/// The parts of a file that limit where a local name is seen, besides its block: the arms of the `match`es, and the
/// declarations, whose value does not see their own name.
#[derive(Default)]
struct Limits {
    arms: Vec<Range<usize>>,
    declarations: Vec<Range<usize>>,
}

impl Limits {
    fn arms_of(&mut self, starts: Vec<usize>, end: usize) {
        for (i, &start) in starts.iter().enumerate() {
            self.arms.push(start..starts.get(i + 1).copied().unwrap_or(end));
        }
    }

    fn entries(&mut self, entries: &[ElementEntry]) {
        for entry in entries {
            match entry {
                ElementEntry::If { branches, otherwise } => {
                    branches.iter().for_each(|(_, body)| self.entries(body));
                    otherwise.iter().for_each(|body| self.entries(body));
                }
                ElementEntry::For { body, .. } => self.entries(body),
                ElementEntry::Match { arms, .. } => {
                    self.arms_of(arms.iter().map(|a| a.pattern.span().start).collect(), usize::MAX);
                    arms.iter().for_each(|a| self.entries(std::slice::from_ref(&a.body)));
                }
                ElementEntry::Prop(_) | ElementEntry::Bare(_) | ElementEntry::Child(_) => {}
            }
        }
    }

    fn visit(&mut self, node: Node) {
        match node {
            Node::Stmt(Stmt::Let { span, .. } | Stmt::Var { span, .. } | Stmt::Reactive { span, .. }) => {
                self.declarations.push(span.clone());
            }
            Node::Expr(e) => match &e.kind {
                ExprKind::Match { arms, .. } => {
                    self.arms_of(arms.iter().map(|a| a.pattern.span().start).collect(), usize::MAX);
                }
                ExprKind::Element { entries, .. } => self.entries(entries),
                _ => {}
            },
            _ => {}
        }
    }

    /// Whether a name declared at `decl` can be seen at `offset`, as far as these limits go.
    fn allow(&self, text: &str, decl: usize, offset: usize) -> bool {
        let own_value = self.declarations.iter().any(|d| {
            // A value that is not finished goes on to the end of its line.
            let rest = |from: usize| from <= offset && !text[from..offset].contains('\n');
            d.contains(&decl) && (offset <= d.end || rest(d.end))
        });
        // A declaration contains the whole functions of its value, with their own names.
        let innermost = self.declarations.iter().filter(|d| d.contains(&decl)).max_by_key(|d| d.start);
        let own_value = own_value
            && innermost.is_some_and(|d| {
                let head = text[d.clone()].find('=').map_or(d.end, |i| d.start + i);
                decl < head && (offset <= d.end || !text[d.end..offset].contains('\n'))
            });
        !own_value && self.arms.iter().filter(|a| a.contains(&decl)).all(|a| a.contains(&offset))
    }
}

impl Query<'_> {
    /// `complete`: the names that can stand at `offset` and start with the letters already written there, ignoring case.
    /// The nearest local names come first, then the items of the package, the imported packages, what is built in, and
    /// the keywords. Empty where a new name is written, and in comments and strings.
    pub fn complete(&self, at: FileRef, offset: usize) -> Vec<Completion> {
        let text = self.source(at);
        let Some(cursor) = Cursor::new(text, offset) else { return Vec::new() };
        let mut out = match cursor.context() {
            Context::Nothing => Vec::new(),
            Context::Keywords(keywords) => keywords.into_iter().map(keyword).collect(),
            Context::Type => self.visible_types(at),
            Context::Member(base, in_type) => {
                let locals = self.visible_locals(at, &cursor);
                if locals.iter().any(|l| l.name == base) {
                    Vec::new()
                } else {
                    self.members(at, &base, in_type)
                }
            }
            Context::Value(keywords) => {
                let mut out = self.visible_locals(at, &cursor);
                out.extend(self.visible_items(at));
                out.extend(keywords.into_iter().map(keyword));
                out
            }
        };
        let written = text[cursor.word..offset].to_lowercase();
        let mut seen = HashSet::new();
        out.retain(|c| c.name.to_lowercase().starts_with(&written) && seen.insert(c.name.clone()));
        out
    }

    /// The local names that the position sees, the nearest first.
    fn visible_locals(&self, at: FileRef, cursor: &Cursor) -> Vec<Completion> {
        let mut limits = Limits::default();
        let file = &self.package(at).files[at.file].file;
        for item in &file.items {
            visit_item(item, &mut |node| limits.visit(node));
        }
        for test in &file.tests {
            visit_test(test, &mut |node| limits.visit(node));
        }
        let text = self.source(at);
        let mut found: Vec<_> = self
            .local_decls(at)
            .filter(|(_, _, _, start)| {
                *start < cursor.word && cursor.sees(*start) && limits.allow(text, *start, cursor.word)
            })
            .collect();
        found.sort_by_key(|(_, _, _, start)| std::cmp::Reverse(*start));
        found.into_iter().filter_map(|(target, name, kind, _)| self.completion(at, &target, name, kind)).collect()
    }

    /// The names of the package that the file `at` sees, its imports, and what is built in.
    fn visible_items(&self, at: FileRef) -> Vec<Completion> {
        let mut out = Vec::new();
        self.items_of(at, at.package, &|vis, file| vis != Visibility::Local || file == at.file, false, &mut out);
        out.extend(self.imports(at));
        if let Some(prelude) = self.prelude().filter(|&p| p != at.package) {
            self.items_of(at, prelude, &|vis, _| vis == Visibility::Pub, false, &mut out);
        }
        let builtin =
            |name: &str, kind: &'static str| Completion { name: name.into(), kind, signature: None, doc: None };
        out.extend(Builtin::ALL.iter().map(|b| builtin(b.name(), "function")));
        out.extend(ELEMENTS.iter().map(|name| builtin(name, "element")));
        out
    }

    fn visible_types(&self, at: FileRef) -> Vec<Completion> {
        let mut out = Vec::new();
        self.items_of(at, at.package, &|vis, file| vis != Visibility::Local || file == at.file, true, &mut out);
        if let Some(prelude) = self.prelude().filter(|&p| p != at.package) {
            self.items_of(at, prelude, &|vis, _| vis == Visibility::Pub, true, &mut out);
        }
        out.extend(TYPES.iter().map(|name| Completion {
            name: name.to_string(),
            kind: "type",
            signature: None,
            doc: None,
        }));
        out.extend(self.imports(at));
        out
    }

    /// The packages that the file imports.
    fn imports(&self, at: FileRef) -> Vec<Completion> {
        let imports = &self.package(at).files[at.file].file.imports;
        let targets = imports.iter().enumerate().map(|(decl, import)| {
            let target = Target::Import { package: at.package, file: at.file, decl };
            self.completion(at, &target, import_name(import), "package")
        });
        targets.flatten().collect()
    }

    /// What can follow `base.`: the public contents of an imported package, or the variants of an enum.
    fn members(&self, at: FileRef, base: &str, in_type: bool) -> Vec<Completion> {
        let own = self.package(at);
        let mut out = Vec::new();
        if let Some(import) = own.files[at.file].file.imports.iter().find(|i| import_name(i) == base) {
            if let Some(package) = self.package_named(&import.path) {
                self.items_of(at, package, &|vis, _| vis == Visibility::Pub, in_type, &mut out);
            }
        } else if let Some(enum_id) = self.enum_by_name(own, base).filter(|_| !in_type) {
            if let Some((_, Item::Enum(en))) = self.item_by_global(enum_id) {
                let variants = en.variants.iter().enumerate().map(|(tag, v)| {
                    self.completion(at, &Target::Variant { enum_id, tag }, v.name.name.clone(), "variant")
                });
                out.extend(variants.flatten());
            }
        }
        out
    }

    /// The items of the package with the index `package` that `visible` accepts by their visibility and file: its types, or
    /// its values. The variants of an enum are values; one whose name two enums have is written with its enum.
    fn items_of(
        &self,
        at: FileRef,
        package: usize,
        visible: &dyn Fn(Visibility, usize) -> bool,
        types: bool,
        out: &mut Vec<Completion>,
    ) {
        let pkg = self.package(FileRef { package, file: 0 });
        let variants = |name: &str| {
            let enums = pkg.files.iter().flat_map(|f| &f.file.items).filter_map(|item| match item {
                Item::Enum(en) => Some(en),
                _ => None,
            });
            enums.flat_map(|en| &en.variants).filter(|v| v.name.name == name).count()
        };
        let mut global = pkg.item_base;
        for (f, file) in pkg.files.iter().enumerate() {
            for item in &file.file.items {
                let target = Target::Item(global);
                global += 1;
                let (name, kind, vis) = match item {
                    Item::Fn(f) if f.component.is_some() => (&f.name, "component", f.vis),
                    Item::Fn(f) => (&f.name, "fn", f.vis),
                    Item::Let(l) => match &l.pattern {
                        Pattern::Bind { name, .. } => (name, "let", l.vis),
                        _ => continue,
                    },
                    Item::Enum(en) => (&en.name, "enum", en.vis),
                    Item::Alias(a) => (&a.name, "type", a.vis),
                };
                if !visible(vis, f) {
                    continue;
                }
                let is_type = matches!(kind, "enum" | "type");
                // An enum of the package can qualify its variants, so its name can start a value.
                if is_type == types || kind == "enum" && package == at.package {
                    out.extend(self.completion(at, &target, name.name.clone(), kind));
                }
                if let (Item::Enum(en), false) = (item, types) {
                    let Target::Item(enum_id) = target else { continue };
                    for (tag, v) in en.variants.iter().enumerate() {
                        let shared = package == at.package && variants(&v.name.name) > 1;
                        let name =
                            if shared { format!("{}.{}", en.name.name, v.name.name) } else { v.name.name.clone() };
                        out.extend(self.completion(at, &Target::Variant { enum_id, tag }, name, "variant"));
                    }
                }
            }
        }
        if !types {
            for intrinsic in &pkg.intrinsics {
                let public = kachel_std::intrinsics_of(&pkg.name).any(|i| i.name == intrinsic.name && i.public);
                if public || package == at.package {
                    out.extend(self.completion(at, &Target::Item(intrinsic.global), intrinsic.name.clone(), "fn"));
                }
            }
        }
    }

    fn completion(&self, at: FileRef, target: &Target, name: String, kind: &'static str) -> Option<Completion> {
        let hover = self.hover_target(at, target, 0..0)?;
        let signature = hover.signature.lines().next().unwrap_or("").to_string();
        Some(Completion { name, kind, signature: Some(signature), doc: hover.doc })
    }

    fn prelude(&self) -> Option<usize> {
        self.package_named(PRELUDE_PATH)
    }

    fn package(&self, at: FileRef) -> &CheckedPackage {
        &self.analysis.packages[at.package]
    }

    fn package_named(&self, path: &str) -> Option<usize> {
        self.analysis.packages.iter().position(|p| p.name == path)
    }
}

fn keyword(name: &'static str) -> Completion {
    Completion { name: name.to_string(), kind: "keyword", signature: None, doc: None }
}

#[cfg(test)]
mod tests {
    use super::Completion;
    use crate::analyze;
    use crate::load::Arg;
    use crate::query::Query;

    /// The completions at the `@` of `main`, in a project with the package `geo` and a second file of the root package.
    fn complete(name: &str, main: &str) -> Vec<Completion> {
        let dir = std::env::temp_dir().join(format!("kachel-complete-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("geo")).expect("a directory");
        let geo = "pub fn area(side: float): float\n  side\nend\n\nfn inner(): int\n  1\nend\n\n\
                   pub enum Shape\n  Round\n  Flat(int)\nend\n";
        std::fs::write(dir.join("geo/geo.kl"), geo).expect("a file");
        std::fs::write(dir.join("other.kl"), "local let hidden = 3\n\nlet shared = 4\n").expect("a file");
        let offset = main.find('@').expect("a position");
        std::fs::write(dir.join("main.kl"), main.replacen('@', "", 1)).expect("a file");
        let analysis = analyze(&[Arg { display: dir.display().to_string(), path: dir.clone() }]).expect("a project");
        let query = Query::new(&analysis);
        let at = query.locate(&dir.join("main.kl")).expect("the file is in the analysis");
        let found = query.complete(at, offset);
        let _ = std::fs::remove_dir_all(&dir);
        found
    }

    /// Checks that `offered` are among the completions at the `@`, and `hidden` are not.
    fn check(name: &str, main: &str, offered: &[&str], hidden: &[&str]) {
        let found = complete(name, main);
        let names: Vec<&str> = found.iter().map(|c| c.name.as_str()).collect();
        for wanted in offered {
            assert!(names.contains(wanted), "{name}: `{wanted}` is missing in {names:?}");
        }
        for unwanted in hidden {
            assert!(!names.contains(unwanted), "{name}: `{unwanted}` is offered in {names:?}");
        }
    }

    fn check_nothing(name: &str, main: &str) {
        assert_eq!(complete(name, main), Vec::new(), "{name}");
    }

    #[test]
    fn a_local_is_seen_in_its_block_and_after_its_declaration() {
        let main = "fn f(first: int): int\n  let before = 1\n  if first > 2 then\n    let inside = 3\n  end\n  \
                    let own = @\n  let after = 2\n  after\nend\n\nfn g(foreign: int): int\n  foreign\nend\n";
        check(
            "block",
            main,
            &["first", "before", "f", "g", "shared"],
            &["inside", "own", "after", "foreign", "hidden"],
        );
        check(
            "else",
            "fn f(c: bool): int\n  if c then\n    let a = 1\n    a\n  else\n    @\n  end\nend\n",
            &["c"],
            &["a"],
        );
        check("loop", "fn f()\n  for item in [1] do\n    @\n  end\nend\n", &["item", "break"], &[]);
        check("iterated", "fn f()\n  for item in @ do\n  end\nend\n", &["f"], &["item"]);
        check("lambda", "let g = fn(x: int)\n  x + @\nend\n", &["x"], &[]);
        check("after_lambda", "fn f()\n  let g = fn(x: int)\n    x\n  end\n  @\nend\n", &["g"], &["x"]);
        check("test_body", "test \"t\"\n  let a = 1\n  @\nend\n", &["a"], &[]);
    }

    #[test]
    fn a_name_of_an_arm_is_seen_in_that_arm() {
        let head = "fn f(o: Option[int]): int\n  match o\n";
        check("arm", &format!("{head}    Some(found) => @found\n    None => 0\n  end\nend\n"), &["found", "o"], &[]);
        check(
            "other_arm",
            &format!("{head}    Some(found) => found\n    None => @0\n  end\nend\n"),
            &["o"],
            &["found"],
        );
    }

    #[test]
    fn the_props_and_the_states_of_a_component_are_seen_in_its_body() {
        let main = "component Pad({text}: {text: string})\n  state count = 0\n  Row {\n    gap = 4px,\n    \
                    Text { text = \"{@} x\" },\n  }\nend\n";
        check("interpolation", main, &["text", "count", "Pad", "Row"], &["component"]);
        check("component_body", "component Pad()\n  @\nend\n", &["state", "derived"], &["pub"]);
        check("function_body", "fn f()\n  @\nend\n", &["let", "var", "end"], &["state", "pub", "break", "else"]);
    }

    #[test]
    fn a_type_place_offers_types_only() {
        for (i, main) in [
            "fn f(a: @)\nend\n",
            "fn f(): @\nend\n",
            "fn f(a: Map[string, @])\nend\n",
            "fn f(a: fn(@) -> int)\nend\n",
            "type Pair = @\n",
            "enum E\n  A(@)\nend\n",
            "import \"geo\"\n\nlet a: @ = 1\n",
        ]
        .iter()
        .enumerate()
        {
            check(&format!("type{i}"), main, &["int", "Option", "Map"], &["shared", "print", "Some", "if"]);
        }
        check("type_of_package", "import \"geo\"\n\nlet a: geo.@\n", &["Shape"], &["area", "Round", "inner"]);
    }

    #[test]
    fn a_dot_offers_the_public_contents_of_a_package_or_the_variants_of_an_enum() {
        // Another error stands before and after the unfinished name.
        let main = "import \"geo\"\n\nlet broken = 1 +\n\nfn f()\n  let a = geo.@\nend\n\nlet wrong: int = true\n";
        check("package", main, &["area", "Round", "Flat"], &["inner", "f", "if"]);
        check("written", "import \"geo\"\n\nlet a = geo.ar@ea\n", &["area"], &["Round"]);
        check("enum", "enum Side\n  Left\n  Right\nend\n\nlet s = Side.@\n", &["Left", "Right"], &["Side"]);
        check("line_before", "import \"geo\"\n\nfn f()\n  geo.\n  geo.@\nend\n", &["area"], &[]);
        check("next_line", "import \"geo\"\n\nlet a = geo.\n@\n", &["fn", "let"], &["area"]);
        check_nothing("shadowed", "import \"geo\"\n\nfn f(geo: int)\n  geo.@\nend\n");
        check_nothing("number", "let a = 1.@\n");
        check_nothing("unknown", "let a = nowhere.@\n");
    }

    #[test]
    fn keywords_fit_their_place() {
        check("top", "@\n", &["fn", "component", "import"], &["if", "end", "f"]);
        check("after_pub", "pub @\n", &["fn", "enum"], &["import", "pub"]);
        check("condition", "fn f(a: bool)\n  if a @\nend\n", &["then", "and"], &["f", "do"]);
        check("while", "fn f(a: bool)\n  while a @\nend\n", &["do", "or"], &["then"]);
        check("branch", "fn f(a: bool)\n  if a then\n    @\nend\n", &["else", "elseif", "end"], &[]);
    }

    #[test]
    fn nothing_is_offered_where_a_new_name_or_text_is_written() {
        for (i, main) in [
            "let @\n",
            "fn @\n",
            "fn f(@)\nend\n",
            "fn f(a: int, @)\nend\n",
            "enum E\n  @\nend\n",
            "-- a comment @\n",
            "let a = \"text @\"\n",
            "let a = 12@\n",
            "import @\n",
        ]
        .iter()
        .enumerate()
        {
            check_nothing(&format!("nothing{i}"), main);
        }
    }

    #[test]
    fn a_shared_variant_name_is_written_with_its_enum() {
        let main = "enum A\n  On\n  Off\nend\n\nenum B\n  On\nend\n\nlet a = @\n";
        check("shared_variant", main, &["A.On", "B.On", "Off"], &["On"]);
    }
}
