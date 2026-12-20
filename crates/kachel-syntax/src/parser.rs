//! Recursive-descent parser for the M1 subset of SPEC section 4. Recovery works per item: after an
//! error the parser skips to the next item start or to the `end` that closes the open blocks.

use crate::ast::*;
use crate::lexer::{color_rgba, duration_ms, int_value, length_px, lex, unescape, Kind, Token};
use crate::SyntaxError;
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
    let toks: Vec<Token> = tokens
        .into_iter()
        .filter(|t| !matches!(t.kind, Kind::LineComment | Kind::DocComment))
        .collect();
    let mut parser = Parser {
        src,
        toks,
        pos: 0,
        next_id: first_id,
        open: 0,
        in_fn: false,
        loop_depth: 0,
        prev_end: 0,
    };
    let (file, parse_errors) = parser.file();
    errors.extend(parse_errors);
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
    let toks: Vec<Token> = tokens
        .into_iter()
        .filter(|t| !matches!(t.kind, Kind::LineComment | Kind::DocComment))
        .collect();
    let mut parser = Parser {
        src,
        toks,
        pos: 0,
        next_id: 0,
        open: 0,
        in_fn: false,
        loop_depth: 0,
        prev_end: 0,
    };
    let ty = parser.type_expr()?;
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
    let toks: Vec<Token> = tokens
        .into_iter()
        .filter(|t| !matches!(t.kind, Kind::LineComment | Kind::DocComment))
        .collect();
    let mut parser = Parser {
        src,
        toks,
        pos: 0,
        next_id: 0,
        open: 0,
        in_fn: false,
        loop_depth: 0,
        prev_end: 0,
    };
    let ty = parser.type_expr()?;
    let wheres = parser.where_clause()?;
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
}

impl<'a> Parser<'a> {
    // ----- items and recovery -------------------------------------------------------------------

    fn file(&mut self) -> (File, Vec<SyntaxError>) {
        let mut imports = Vec::new();
        let mut items = Vec::new();
        let mut tests = Vec::new();
        let mut errors = Vec::new();
        while !self.at_eof() {
            let start = self.pos;
            let open0 = self.open;
            if self.at_kw("import") {
                match self.import() {
                    Ok(import) => imports.push(import),
                    Err(e) => {
                        errors.push(e);
                        self.recover(open0, start);
                    }
                }
                continue;
            }
            if self.at_kw("test") {
                match self.test_item() {
                    Ok(test) => tests.push(test),
                    Err(e) => {
                        errors.push(e);
                        self.recover(open0, start);
                    }
                }
                continue;
            }
            match self.item() {
                Ok(item) => items.push(item),
                Err(e) => {
                    errors.push(e);
                    self.recover(open0, start);
                }
            }
        }
        (File { imports, items, tests }, errors)
    }

    /// `test "name" block end`. The body is not a function: `return` and `var` are not allowed in it.
    fn test_item(&mut self) -> PResult<TestItem> {
        let start = self.bump().span.start;
        let tok = self.peek().clone();
        if !matches!(tok.kind, Kind::Str) {
            return Err(self.unexpected("a plain string with the name of the test"));
        }
        self.bump();
        let name = unescape(self.piece_text(&tok.span));
        self.open += 1;
        self.in_fn = false;
        self.loop_depth = 0;
        let body = self.block()?;
        let end = self.expect_kw("end")?;
        self.open -= 1;
        Ok(TestItem {
            name,
            name_span: tok.span,
            body,
            span: start..end.end,
        })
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
        Ok(Import {
            path,
            path_span: tok.span,
            alias,
            span: start..self.prev_end,
        })
    }

    /// Skips to the next item start, or past the `end`s that close the blocks open at the error.
    /// Always consumes at least one token when the error did not happen at an item start.
    fn recover(&mut self, open0: usize, start: usize) {
        let mut need = self.open - open0;
        self.open = open0;
        let mut depth = 0usize;
        while !self.at_eof() {
            let kind = self.kind().clone();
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
        } else if self.at_kw("enum") {
            self.enum_item(vis, vis_span).map(Item::Enum)
        } else if self.at_kw("type") {
            self.alias_item(vis, vis_span).map(Item::Alias)
        } else if had_vis {
            Err(self.unexpected("`fn`, `let`, `enum` or `type`"))
        } else {
            Err(self.unexpected("item"))
        }
    }

    fn fn_item(&mut self, vis: Visibility, vis_span: Option<Range<usize>>) -> PResult<FnItem> {
        let start = self.bump().span.start;
        self.open += 1;
        let name = self.ident()?;
        let params = self.params()?;
        let params_end = self.prev_end;
        let ret = self.opt_type()?;
        let sig_end = self.prev_end;
        let where_clause = self.where_clause()?;
        let saved = (self.in_fn, self.loop_depth);
        self.in_fn = true;
        self.loop_depth = 0;
        let body = self.block()?;
        (self.in_fn, self.loop_depth) = saved;
        let end = self.expect_kw("end")?;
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
            span: start..end.end,
            component: None,
        })
    }

    /// `component Name({props}: type) block end` (SPEC 4, 10.1). The props become one parameter, `<props>`, and the
    /// body starts with a `let` that binds each prop by name. The result is an `Element`.
    fn component_item(&mut self, vis: Visibility, vis_span: Option<Range<usize>>) -> PResult<FnItem> {
        let start = self.bump().span.start;
        self.open += 1;
        let name = self.ident()?;
        self.expect_punct("(")?;
        let mut props = Vec::new();
        let mut props_ty = None;
        if self.at_punct("{") {
            self.bump();
            while !self.at_punct("}") {
                let prop = self.ident()?;
                let default = if self.at_punct("=") {
                    self.bump();
                    Some(self.expr()?)
                } else {
                    None
                };
                props.push(PropDecl { name: prop, default });
                if self.at_punct(",") {
                    self.bump();
                } else {
                    break;
                }
            }
            self.expect_punct("}")?;
            props_ty = self.opt_type()?;
        }
        self.expect_punct(")")?;
        let params_end = self.prev_end;
        let head = start..params_end;
        let saved = (self.in_fn, self.loop_depth);
        self.in_fn = true;
        self.loop_depth = 0;
        let mut body = self.block()?;
        (self.in_fn, self.loop_depth) = saved;
        if !props.is_empty() {
            let fields = props
                .iter()
                .map(|p| FieldPattern {
                    name: p.name.clone(),
                    pattern: Pattern::Bind {
                        name: p.name.clone(),
                        id: self.id(),
                    },
                })
                .collect();
            let value = Expr {
                id: self.id(),
                span: head.clone(),
                kind: ExprKind::Name(COMPONENT_PARAM.to_string()),
            };
            body.stmts.insert(
                0,
                Stmt::Let {
                    pattern: Pattern::Record {
                        fields,
                        span: head.clone(),
                    },
                    ty: None,
                    value,
                    span: head.clone(),
                },
            );
        }
        let end = self.expect_kw("end")?;
        self.open -= 1;
        let param = Param {
            name: Ident {
                name: COMPONENT_PARAM.to_string(),
                span: head.clone(),
            },
            ty: props_ty,
            id: self.id(),
        };
        Ok(FnItem {
            vis,
            vis_span,
            name,
            params: vec![param],
            params_end,
            ret: Some(TypeExpr {
                kind: TypeKind::Element,
                span: head.clone(),
            }),
            where_clause: Vec::new(),
            sig_end: params_end,
            body,
            span: start..end.end,
            component: Some(ComponentSpec { props }),
        })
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
                    message: format!("expected a constraint (num, eq, ord, hash, serde or show), found `{}`", class.name),
                    span: class.span.clone(),
                });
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

    /// `type Name[a, b] = type` (SPEC 4): a structural alias. The name is upper-case, the parameters lower-case.
    fn alias_item(&mut self, vis: Visibility, vis_span: Option<Range<usize>>) -> PResult<AliasItem> {
        let start = self.bump().span.start;
        if !self.upper_at(0) {
            return Err(self.unexpected("a type name starting with an upper-case letter"));
        }
        let name = self.ident()?;
        let mut params = Vec::new();
        if self.at_punct("[") {
            self.bump();
            loop {
                if self.at_punct("]") {
                    break;
                }
                let param = self.ident()?;
                if !param.name.starts_with(|c: char| c.is_ascii_lowercase()) {
                    return Err(SyntaxError {
                        code: "E0101",
                        message: "a type parameter is a lower-case name".into(),
                        span: param.span.clone(),
                    });
                }
                params.push(param);
                if self.at_punct(",") {
                    self.bump();
                } else {
                    break;
                }
            }
            self.expect_punct("]")?;
        }
        self.expect_punct("=")?;
        let body = self.type_expr()?;
        Ok(AliasItem {
            vis,
            vis_span,
            name,
            params,
            body,
            span: start..self.prev_end,
        })
    }

    /// `enum Name[a, b] Variant(T, ...) ... end` (SPEC 4). At least one variant is required.
    fn enum_item(&mut self, vis: Visibility, vis_span: Option<Range<usize>>) -> PResult<EnumItem> {
        let start = self.bump().span.start;
        self.open += 1;
        if !self.upper_at(0) {
            return Err(self.unexpected("an enum name starting with an upper-case letter"));
        }
        let name = self.ident()?;
        let mut params = Vec::new();
        if self.at_punct("[") {
            self.bump();
            loop {
                if self.at_punct("]") {
                    break;
                }
                params.push(self.ident()?);
                if self.at_punct(",") {
                    self.bump();
                } else {
                    break;
                }
            }
            self.expect_punct("]")?;
        }
        let mut variants = Vec::new();
        while !self.at_kw("end") || variants.is_empty() {
            variants.push(self.variant()?);
        }
        let end = self.expect_kw("end")?;
        self.open -= 1;
        Ok(EnumItem {
            vis,
            vis_span,
            name,
            params,
            variants,
            span: start..end.end,
        })
    }

    /// `Name` or `Name(field, name: type, ...)`: a variant of an enum.
    fn variant(&mut self) -> PResult<Variant> {
        if !self.upper_at(0) {
            return Err(self.unexpected("a variant name starting with an upper-case letter"));
        }
        let name = self.ident()?;
        let start = name.span.start;
        let mut fields = Vec::new();
        if self.at_punct("(") {
            self.bump();
            loop {
                if self.at_punct(")") {
                    break;
                }
                let field_name = if matches!(self.kind(), Kind::Ident) && matches!(self.kind_at(1), Kind::Punct(":")) {
                    let ident = self.ident()?;
                    self.bump();
                    Some(ident)
                } else {
                    None
                };
                let ty = self.type_expr()?;
                fields.push(VariantField { name: field_name, ty });
                if self.at_punct(",") {
                    self.bump();
                } else {
                    break;
                }
            }
            self.expect_punct(")")?;
        }
        Ok(Variant {
            name,
            fields,
            span: start..self.prev_end,
        })
    }

    /// The parenthesised parameter list of a function or lambda: `(a, b: int, c: fn(int) -> int)`.
    fn params(&mut self) -> PResult<Vec<Param>> {
        self.expect_punct("(")?;
        let mut params = Vec::new();
        if !self.at_punct(")") {
            loop {
                let name = self.ident()?;
                let ty = self.opt_type()?;
                let id = self.id();
                params.push(Param { name, ty, id });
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
        Ok(params)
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
        let ty = self.opt_type()?;
        self.expect_punct("=")?;
        let value = self.expr()?;
        Ok(LetItem {
            vis,
            vis_span,
            pattern,
            ty,
            value,
            span: start..self.prev_end,
        })
    }

    // ----- types and patterns -------------------------------------------------------------------

    fn opt_type(&mut self) -> PResult<Option<TypeExpr>> {
        if self.at_punct(":") {
            self.bump();
            Ok(Some(self.type_expr()?))
        } else {
            Ok(None)
        }
    }

    fn type_expr(&mut self) -> PResult<TypeExpr> {
        let tok = self.peek().clone();
        match &tok.kind {
            Kind::Ident => {
                let text = self.text(&tok.span);
                // The M2 built-in types have their names; a qualified name is a package's type.
                let unit_type = match text {
                    "Length" => Some(TypeKind::Length),
                    "Duration" => Some(TypeKind::Duration),
                    "Color" => Some(TypeKind::Color),
                    "Regex" => Some(TypeKind::Regex),
                    "Time" => Some(TypeKind::Time),
                    "Element" => Some(TypeKind::Element),
                    _ => None,
                };
                if let (Some(kind), false) = (unit_type, matches!(self.kind_at(1), Kind::Punct("."))) {
                    self.bump();
                    return Ok(TypeExpr {
                        kind,
                        span: tok.span,
                    });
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
                Ok(TypeExpr {
                    kind,
                    span: tok.span,
                })
            }
            Kind::Punct("(") => {
                self.bump();
                if self.at_punct(")") {
                    self.bump();
                    return Ok(TypeExpr {
                        kind: TypeKind::Unit,
                        span: tok.span.start..self.prev_end,
                    });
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
                Ok(TypeExpr {
                    kind: TypeKind::Tuple(items),
                    span: tok.span.start..self.prev_end,
                })
            }
            Kind::Punct("{") => {
                self.bump();
                let mut fields = Vec::new();
                loop {
                    if self.at_punct("}") || self.at_punct("|") {
                        break;
                    }
                    let name = self.ident()?;
                    self.expect_punct(":")?;
                    let ty = self.type_expr()?;
                    fields.push(TypeField { name, ty });
                    if self.at_punct(",") {
                        self.bump();
                    } else {
                        break;
                    }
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
                Ok(TypeExpr {
                    kind: TypeKind::Record { fields, row },
                    span: tok.span.start..self.prev_end,
                })
            }
            Kind::Punct("[") => {
                self.bump();
                let item = self.type_expr()?;
                self.expect_punct("]")?;
                Ok(TypeExpr {
                    kind: TypeKind::Array(Box::new(item)),
                    span: tok.span.start..self.prev_end,
                })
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
                Ok(TypeExpr {
                    kind: TypeKind::Fn(params, Box::new(ret)),
                    span: tok.span.start..self.prev_end,
                })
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
        Ok(TypeExpr {
            kind: TypeKind::Named { qual, name, args },
            span: start..self.prev_end,
        })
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
            return Ok(Pattern::Lit {
                value,
                span: start..tok.span.end,
            });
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
            return Ok(Pattern::Lit {
                value,
                span: tok.span.start..self.prev_end,
            });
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
        Ok(Pattern::Variant {
            qual,
            name,
            args,
            id,
            span: start..self.prev_end,
        })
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
            return Ok(Pattern::Tuple {
                items,
                span: start..close.end,
            });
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
            return Ok(Pattern::Record {
                fields,
                span: start..close.end,
            });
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

    /// Statements up to (not including) `end`, `elseif`, `else` or the end of the file.
    fn block(&mut self) -> PResult<Block> {
        let start = self.peek().span.start;
        let id = self.id();
        let mut stmts = Vec::new();
        loop {
            if self.at_eof() || self.at_kw("end") || self.at_kw("elseif") || self.at_kw("else") {
                break;
            }
            if self.at_punct(";") {
                self.bump();
                continue;
            }
            let stmt = if self.at_kw("let") {
                self.let_stmt()?
            } else if self.at_kw("var") {
                self.var_stmt()?
            } else if self.at_kw("state") || self.at_kw("derived") {
                self.reactive_stmt()?
            } else if self.at_kw("return") {
                self.return_stmt()?
            } else if self.at_kw("break") || self.at_kw("continue") {
                self.jump_stmt()?
            } else {
                let e = self.expr()?;
                if self.at_assign_op() {
                    self.assign_stmt(e)?
                } else {
                    Stmt::Expr(e)
                }
            };
            stmts.push(stmt);
        }
        let span = if stmts.is_empty() {
            start..start
        } else {
            start..self.prev_end
        };
        Ok(Block { id, stmts, span })
    }

    fn let_stmt(&mut self) -> PResult<Stmt> {
        let start = self.bump().span.start;
        let pattern = self.pattern()?;
        let ty = self.opt_type()?;
        self.expect_punct("=")?;
        let value = self.expr()?;
        Ok(Stmt::Let {
            pattern,
            ty,
            value,
            span: start..self.prev_end,
        })
    }

    /// `state name [: type] = value` or `derived name [: type] = value`. Where it may appear is sema's business.
    fn reactive_stmt(&mut self) -> PResult<Stmt> {
        let kw = self.bump();
        let start = kw.span.start;
        let kind = if self.text(&kw.span) == "state" {
            ReactiveKind::State
        } else {
            ReactiveKind::Derived
        };
        let name = self.ident()?;
        let id = self.id();
        let ty = self.opt_type()?;
        self.expect_punct("=")?;
        let value = self.expr()?;
        Ok(Stmt::Reactive {
            kind,
            name,
            id,
            ty,
            value,
            span: start..self.prev_end,
        })
    }

    fn var_stmt(&mut self) -> PResult<Stmt> {
        let kw = self.peek().span.clone();
        if !self.in_fn {
            return Err(SyntaxError {
                code: "E0106",
                message: "`var` outside a function body".into(),
                span: kw,
            });
        }
        let start = self.bump().span.start;
        let name = self.ident()?;
        let id = self.id();
        let ty = self.opt_type()?;
        self.expect_punct("=")?;
        let value = self.expr()?;
        Ok(Stmt::Var {
            name,
            id,
            ty,
            value,
            span: start..self.prev_end,
        })
    }

    /// `break` and `continue`, which are only allowed inside a `while` loop.
    fn jump_stmt(&mut self) -> PResult<Stmt> {
        let kw = self.bump().span;
        if self.loop_depth == 0 {
            let word = self.text(&kw);
            return Err(SyntaxError {
                code: "E0105",
                message: format!("`{word}` outside a loop"),
                span: kw,
            });
        }
        Ok(if self.text(&kw) == "break" {
            Stmt::Break { span: kw }
        } else {
            Stmt::Continue { span: kw }
        })
    }

    fn at_assign_op(&self) -> bool {
        matches!(
            self.kind(),
            Kind::Punct("=" | "+=" | "-=" | "*=" | "/=")
        )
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
            return Err(SyntaxError {
                code: "E0101",
                message: "expected a variable before the assignment operator".into(),
                span: target.span.clone(),
            });
        }
        let value = self.expr()?;
        Ok(Stmt::Assign {
            span: target.span.start..self.prev_end,
            target,
            op,
            op_span,
            value,
        })
    }

    fn return_stmt(&mut self) -> PResult<Stmt> {
        let kw = self.peek().span.clone();
        if !self.in_fn {
            return Err(SyntaxError {
                code: "E0101",
                message: "expected expression, found `return` outside a function".into(),
                span: kw,
            });
        }
        self.bump();
        let value = if self.can_start_expr() {
            Some(self.expr()?)
        } else {
            None
        };
        Ok(Stmt::Return {
            value,
            span: kw.start..self.prev_end,
        })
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

    /// `pipe_expr = or_expr ("|>" or_expr)*`, left-associative, the lowest precedence (SPEC 4).
    fn expr(&mut self) -> PResult<Expr> {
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
                Expr {
                    id,
                    span,
                    kind: ExprKind::Call { callee, args },
                }
            }
            kind => {
                let callee = Expr {
                    id,
                    span: rhs_span,
                    kind,
                };
                let call = self.id();
                Expr {
                    id: call,
                    span,
                    kind: ExprKind::Call {
                        callee: Box::new(callee),
                        args: vec![lhs],
                    },
                }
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
            return Ok(Expr {
                id,
                span,
                kind: ExprKind::Try {
                    op_span,
                    operand: Box::new(operand),
                },
            });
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
        Ok(Expr {
            id,
            span,
            kind: ExprKind::Unary {
                op,
                op_span,
                operand: Box::new(operand),
            },
        })
    }

    fn postfix(&mut self) -> PResult<Expr> {
        let mut e = self.primary()?;
        loop {
            if self.at_punct(".") {
                self.bump();
                let name = self.ident()?;
                let span = e.span.start..name.span.end;
                let id = self.id();
                e = Expr {
                    id,
                    span,
                    kind: ExprKind::Member {
                        base: Box::new(e),
                        name,
                    },
                };
                continue;
            }
            // A `[` or `(` that starts a line begins a new statement or arm (ADR 0013), not an index or a call.
            if self.at_punct("[") && !self.toks[self.pos].newline_before {
                self.bump();
                let index = self.expr()?;
                let close = self.expect_punct("]")?;
                let span = e.span.start..close.end;
                let id = self.id();
                e = Expr {
                    id,
                    span,
                    kind: ExprKind::Index {
                        base: Box::new(e),
                        index: Box::new(index),
                    },
                };
                continue;
            }
            if !self.at_punct("(") || self.toks[self.pos].newline_before {
                break;
            }
            self.bump();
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
            let close = self.expect_punct(")")?;
            let span = e.span.start..close.end;
            let id = self.id();
            e = Expr {
                id,
                span,
                kind: ExprKind::Call {
                    callee: Box::new(e),
                    args,
                },
            };
        }
        Ok(e)
    }

    fn primary(&mut self) -> PResult<Expr> {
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
                ExprKind::Element {
                    qual: Some(qual),
                    name,
                    entries,
                }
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
                let cond = self.expr()?;
                self.expect_kw("do")?;
                self.loop_depth += 1;
                let body = self.block()?;
                self.loop_depth -= 1;
                self.expect_kw("end")?;
                self.open -= 1;
                ExprKind::While {
                    cond: Box::new(cond),
                    body,
                }
            }
            Kind::Keyword("do") => {
                self.bump();
                self.open += 1;
                let block = self.block()?;
                self.expect_kw("end")?;
                self.open -= 1;
                ExprKind::Block(block)
            }
            Kind::Punct("(") => {
                self.bump();
                if self.at_punct(")") {
                    self.bump();
                    ExprKind::Unit
                } else {
                    let first = self.expr()?;
                    if !self.at_punct(",") {
                        self.expect_punct(")")?;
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
                    self.expect_punct(")")?;
                    ExprKind::Tuple(items)
                }
            }
            Kind::Punct("{") => self.brace_expr()?,
            Kind::Punct("[") => {
                self.bump();
                let mut items = Vec::new();
                while !self.at_punct("]") {
                    items.push(self.expr()?);
                    if self.at_punct(",") {
                        self.bump();
                    } else {
                        break;
                    }
                }
                self.expect_punct("]")?;
                ExprKind::Array(items)
            }
            Kind::Keyword("for") => {
                self.bump();
                self.open += 1;
                let pattern = self.pattern()?;
                self.expect_kw("in")?;
                let iter = self.expr()?;
                self.expect_kw("do")?;
                self.loop_depth += 1;
                let body = self.block()?;
                self.loop_depth -= 1;
                self.expect_kw("end")?;
                self.open -= 1;
                ExprKind::For {
                    pattern,
                    iter: Box::new(iter),
                    body,
                }
            }
            Kind::Invalid => {
                self.bump();
                ExprKind::Int(0)
            }
            _ => return Err(self.unexpected("expression")),
        };
        let id = self.id();
        Ok(Expr {
            id,
            span: tok.span.start..self.prev_end,
            kind,
        })
    }

    /// A record literal or a record update, at `{`: `{}`, `{x = a, y}` or `{base with x = a}`.
    fn brace_expr(&mut self) -> PResult<ExprKind> {
        self.bump();
        if self.at_punct("}") {
            self.bump();
            return Ok(ExprKind::Record(Vec::new()));
        }
        let literal = matches!(self.kind(), Kind::Ident) && matches!(self.kind_at(1), Kind::Punct("=" | "," | "}"));
        if literal {
            return Ok(ExprKind::Record(self.field_inits()?));
        }
        let base = self.expr()?;
        self.expect_kw("with")?;
        let fields = self.field_inits()?;
        Ok(ExprKind::RecordUpdate {
            base: Box::new(base),
            fields,
        })
    }

    /// The entries of an element, up to and including the closing `}` (SPEC 10.1). At the top level a bare name is a
    /// property or a child (sema decides); in control flow it is a child.
    fn element_entries(&mut self) -> PResult<Vec<ElementEntry>> {
        let entries = self.entries(false)?;
        self.expect_punct("}")?;
        Ok(entries)
    }

    /// Entries separated by commas, up to a token that ends them (not consumed): `}`, `end`, `elseif` or `else`.
    /// `nested` is true inside control flow, where a property is E0113.
    fn entries(&mut self, nested: bool) -> PResult<Vec<ElementEntry>> {
        let mut entries = Vec::new();
        while !(self.at_punct("}") || self.at_kw("end") || self.at_kw("elseif") || self.at_kw("else")) {
            entries.push(self.entry(nested)?);
            if self.at_punct(",") {
                self.bump();
            } else {
                break;
            }
        }
        Ok(entries)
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
                return Err(SyntaxError {
                    code: "E0113",
                    message: "a property is not allowed inside `if`, `for` or `match` in an element".into(),
                    span: self.peek().span.clone(),
                });
            }
            let name = self.ident()?;
            self.bump();
            let value = self.expr()?;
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
        let cond = self.expr()?;
        self.expect_kw("then")?;
        let mut branches = vec![(cond, self.entries(true)?)];
        let mut otherwise = None;
        loop {
            if self.at_kw("elseif") {
                self.bump();
                let cond = self.expr()?;
                self.expect_kw("then")?;
                branches.push((cond, self.entries(true)?));
            } else if self.at_kw("else") {
                self.bump();
                otherwise = Some(self.entries(true)?);
                break;
            } else {
                break;
            }
        }
        self.expect_kw("end")?;
        self.open -= 1;
        Ok(ElementEntry::If { branches, otherwise })
    }

    /// `for pattern in iter key key do entries end` as an element entry. The key is required (E0112).
    fn for_entry(&mut self) -> PResult<ElementEntry> {
        self.bump();
        self.open += 1;
        let pattern = self.pattern()?;
        self.expect_kw("in")?;
        let iter = self.expr()?;
        if !self.at_kw("key") {
            return Err(SyntaxError {
                code: "E0112",
                message: "a `for` in an element needs a key: add `key <expr>` before `do`".into(),
                span: self.peek().span.clone(),
            });
        }
        self.bump();
        let key = self.expr()?;
        self.expect_kw("do")?;
        let body = self.entries(true)?;
        self.expect_kw("end")?;
        self.open -= 1;
        Ok(ElementEntry::For {
            pattern,
            iter: Box::new(iter),
            key: Box::new(key),
            body,
        })
    }

    /// `match scrutinee (pattern [if guard] => entry)+ end` as an element entry.
    fn match_entry(&mut self) -> PResult<ElementEntry> {
        self.bump();
        self.open += 1;
        let scrutinee = self.expr()?;
        let mut arms = Vec::new();
        while !self.at_kw("end") || arms.is_empty() {
            let pattern = self.pattern()?;
            let guard = if self.at_kw("if") {
                self.bump();
                Some(self.expr()?)
            } else {
                None
            };
            self.expect_punct("=>")?;
            let body = self.entry(true)?;
            arms.push(ElementArm { pattern, guard, body });
        }
        self.expect_kw("end")?;
        self.open -= 1;
        Ok(ElementEntry::Match {
            scrutinee: Box::new(scrutinee),
            arms,
        })
    }

    /// The fields of a record, up to and including the closing `}`. A field is `name = value` or
    /// `name` alone; at least one field is required. A trailing comma is allowed.
    fn field_inits(&mut self) -> PResult<Vec<FieldInit>> {
        let mut fields = Vec::new();
        loop {
            let name = self.ident()?;
            let value = if self.at_punct("=") {
                self.bump();
                self.expr()?
            } else {
                let id = self.id();
                Expr {
                    id,
                    span: name.span.clone(),
                    kind: ExprKind::Name(name.name.clone()),
                }
            };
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
        self.expect_punct("}")?;
        Ok(fields)
    }

    /// `fn(params) [: type] block end`, the lambda form of SPEC section 4. Like a function body, its
    /// block allows `return` and `var`, and no `break` outside a loop inside it.
    fn lambda(&mut self) -> PResult<ExprKind> {
        self.bump();
        self.open += 1;
        let params = self.params()?;
        let ret = self.opt_type()?;
        let saved = (self.in_fn, self.loop_depth);
        self.in_fn = true;
        self.loop_depth = 0;
        let body = self.block()?;
        (self.in_fn, self.loop_depth) = saved;
        self.expect_kw("end")?;
        self.open -= 1;
        Ok(ExprKind::Lambda { params, ret, body })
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
                _ => return Err(self.unexpected("`}`")),
            }
        }
        Ok(ExprKind::Str(parts))
    }

    /// The text of a string piece without its delimiters: the leading `"` or `}` and the trailing
    /// `"` or `{`. A piece the lexer reported as unterminated has no trailing delimiter.
    fn piece_text(&self, span: &Range<usize>) -> &'a str {
        let text = self.text(span);
        let end = if text.len() > 1 && (text.ends_with('"') || text.ends_with('{')) {
            text.len() - 1
        } else {
            text.len()
        };
        &text[1..end]
    }

    /// `if c then b {elseif c then b} [else b] end`. Each `elseif` becomes a nested `If`.
    /// `match scrutinee arm+ end` (SPEC 4). Each arm is `pattern [if guard] => expr`.
    fn match_expr(&mut self) -> PResult<Expr> {
        let kw = self.bump().span;
        self.open += 1;
        let scrutinee = self.expr()?;
        let mut arms = Vec::new();
        while !self.at_kw("end") || arms.is_empty() {
            let start = self.peek().span.start;
            let pattern = self.pattern()?;
            let guard = if self.at_kw("if") {
                self.bump();
                Some(self.expr()?)
            } else {
                None
            };
            self.expect_punct("=>")?;
            let body = self.expr()?;
            arms.push(Arm {
                pattern,
                guard,
                body,
                span: start..self.prev_end,
            });
        }
        let end = self.expect_kw("end")?;
        self.open -= 1;
        let id = self.id();
        Ok(Expr {
            id,
            span: kw.start..end.end,
            kind: ExprKind::Match {
                scrutinee: Box::new(scrutinee),
                arms,
            },
        })
    }

    fn if_expr(&mut self) -> PResult<Expr> {
        let kw = self.bump().span;
        self.open += 1;
        let mut branches = Vec::new();
        let cond = self.expr()?;
        self.expect_kw("then")?;
        let then = self.block()?;
        branches.push((kw.clone(), cond, then));
        let mut els: Option<Expr> = None;
        loop {
            if self.at_kw("elseif") {
                let kw2 = self.bump().span;
                let cond = self.expr()?;
                self.expect_kw("then")?;
                let block = self.block()?;
                branches.push((kw2, cond, block));
            } else if self.at_kw("else") {
                self.bump();
                let block = self.block()?;
                let span = block.span.clone();
                let id = self.id();
                els = Some(Expr {
                    id,
                    span,
                    kind: ExprKind::Block(block),
                });
                break;
            } else {
                break;
            }
        }
        let end = self.expect_kw("end")?;
        self.open -= 1;

        let mut acc: Option<Box<Expr>> = els.map(Box::new);
        for (kw, cond, then) in branches.into_iter().rev() {
            let id = self.id();
            let node = Expr {
                id,
                span: kw.start..end.end,
                kind: ExprKind::If {
                    kw_span: kw,
                    cond: Box::new(cond),
                    then,
                    els: acc.take(),
                },
            };
            acc = Some(Box::new(node));
        }
        Ok(*acc.expect("an if has at least one branch"))
    }

    fn binary(&mut self, op: BinOp, op_span: Range<usize>, lhs: Expr, rhs: Expr) -> Expr {
        let span = lhs.span.start..rhs.span.end;
        let id = self.id();
        Expr {
            id,
            span,
            kind: ExprKind::Binary {
                op,
                op_span,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            },
        }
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

    fn expect_kw(&mut self, kw: &str) -> PResult<Range<usize>> {
        if self.at_kw(kw) {
            Ok(self.bump().span)
        } else {
            Err(self.unexpected(&format!("`{kw}`")))
        }
    }

    fn ident(&mut self) -> PResult<Ident> {
        if matches!(self.kind(), Kind::Ident) {
            let tok = self.bump();
            let name = self.text(&tok.span).to_string();
            Ok(Ident {
                name,
                span: tok.span,
            })
        } else {
            Err(self.unexpected("identifier"))
        }
    }
}

/// Whether an expression is a place that can be assigned to: a name, or a field or index below a name.
fn is_place(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Name(_) => true,
        ExprKind::Member { base, .. } | ExprKind::Index { base, .. } => is_place(base),
        _ => false,
    }
}
