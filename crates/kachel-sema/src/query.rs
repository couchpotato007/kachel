//! The queries of `kachel query` (SPEC 11.1, ADR 0010): the type at a position, the symbols of packages, the
//! definition of a name and its references. They are functions over the `Analysis` of a project; the CLI parses the
//! arguments and prints the results. Queries work on the packages that were checked, so a project with errors
//! still answers for the packages without syntax errors.

use crate::nodes::{visit_item, visit_test, Node};
use crate::{Analysis, CheckedPackage, Res};
use kachel_diag::{span_of, Diagnostic, Pos, Severity, Span};
use kachel_std::PRELUDE_PATH;
use kachel_syntax::ast::{Expr, ExprKind, Item, NodeId, Pattern, Visibility};
use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::ops::Range;
use std::path::Path;

/// A file of the analysed project: the index of its package and of the file in that package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileRef {
    pub package: usize,
    pub file: usize,
}

/// What a name refers to, as the queries see it. Items are global ids, as in `Res`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    Item(usize),
    Variant {
        enum_id: usize,
        tag: usize,
    },
    /// A parameter or a binding of a package, by its node id.
    Local {
        package: usize,
        id: NodeId,
    },
    /// A package bound by an import: the package index, the file and the index of the `import` declaration.
    Import {
        package: usize,
        file: usize,
        decl: usize,
    },
}

/// A place where a name occurs: its definition or a use.
struct Occurrence {
    file: FileRef,
    span: Range<usize>,
    target: Target,
}

/// An expression or a pattern that `type-at` can answer for, with its type text (if it has one).
struct Candidate {
    file: FileRef,
    span: Range<usize>,
    kind: &'static str,
    text: Option<String>,
}

/// The declaration of a local binding: a parameter or a `let`, `var`, `for` or `match` binding.
struct Decl {
    name: String,
    kind: &'static str,
    file: FileRef,
    span: Range<usize>,
}

/// A definition before its span is turned into line and column.
struct Def {
    name: String,
    kind: &'static str,
    file: Option<FileRef>,
    span: Option<Range<usize>>,
}

/// The answer of `type-at`: the type text (`None` if there is no expression or pattern there), with the kind and the
/// span of the node. The fields after `type` are left out when there is no node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TypeAt {
    #[serde(rename = "type")]
    pub ty: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub span: Option<Span>,
}

/// A definition as the queries print it (`defs`, and the symbol of `refs`). `file` and `span` are empty for a
/// standard intrinsic, which is implemented in Rust and has no source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Definition {
    pub name: String,
    pub kind: &'static str,
    pub file: Option<String>,
    pub span: Option<Span>,
}

/// One reference of a symbol: the file it is in and the span of the name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reference {
    pub file: String,
    pub span: Span,
}

/// The answer of `refs`: the symbol and all its references, the definition included, sorted by file and position.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct References {
    pub symbol: Definition,
    pub references: Vec<Reference>,
}

/// One top-level name of a package, or a test (`symbols`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Symbol {
    pub name: String,
    /// The import path of the package (`""` for a root package).
    pub package: String,
    pub kind: &'static str,
    pub visibility: &'static str,
    #[serde(rename = "type")]
    pub ty: Option<String>,
    pub file: Option<String>,
    pub span: Option<Span>,
    pub doc: Option<String>,
    /// The signature line as the source writes it (`fn run(argv: [string]): ...`, `type Options = {...}`). Not part of
    /// the JSON of `symbols`; `kachel doc` prints it.
    #[serde(skip)]
    pub signature: Option<String>,
    /// Whether the function runs in a shader on the GPU (ADR 0083, M8-08): set for the functions of `std/math`,
    /// absent for the others.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu: Option<bool>,
}

/// The index of an analysis: every occurrence of a name, every expression and pattern with its type, and the
/// local declarations. Built once per command.
pub struct Query<'a> {
    analysis: &'a Analysis,
    occurrences: Vec<Occurrence>,
    candidates: Vec<Candidate>,
    locals: HashMap<(usize, NodeId), Decl>,
}

impl<'a> Query<'a> {
    pub fn new(analysis: &'a Analysis) -> Query<'a> {
        let mut q = Query { analysis, occurrences: Vec::new(), candidates: Vec::new(), locals: HashMap::new() };
        for (p, pkg) in analysis.packages.iter().enumerate() {
            let mut global = pkg.item_base;
            for (f, file) in pkg.files.iter().enumerate() {
                let fr = FileRef { package: p, file: f };
                for item in &file.file.items {
                    q.index_item(fr, global, item, pkg);
                    global += 1;
                }
                for test in &file.file.tests {
                    visit_test(test, &mut |v| q.visit(fr, pkg, v));
                }
            }
        }
        q
    }

    /// The file of the analysed project at `path` (canonical or not), if it was checked.
    pub fn locate(&self, path: &Path) -> Option<FileRef> {
        let wanted = fs::canonicalize(path).ok()?;
        for (p, pkg) in self.analysis.packages.iter().enumerate() {
            for (f, file) in pkg.files.iter().enumerate() {
                if fs::canonicalize(&file.disk_path).ok().as_ref() == Some(&wanted) {
                    return Some(FileRef { package: p, file: f });
                }
            }
        }
        None
    }

    /// The path a file is reported under (relative to the project root).
    pub fn path(&self, at: FileRef) -> &str {
        &self.analysis.packages[at.package].files[at.file].path
    }

    fn text(&self, at: FileRef) -> &str {
        &self.analysis.packages[at.package].files[at.file].text
    }

    /// `type-at`: the innermost expression or pattern whose span contains `offset`.
    pub fn type_at(&self, at: FileRef, offset: usize) -> TypeAt {
        // Candidates are listed parents first, so among equally long spans the last one is the innermost.
        let found = self
            .candidates
            .iter()
            .rev()
            .filter(|c| c.file == at && c.span.start <= offset && offset < c.span.end)
            .min_by_key(|c| c.span.len());
        match found {
            Some(c) if c.text.is_some() => {
                TypeAt { ty: c.text.clone(), kind: Some(c.kind), span: Some(span_of(self.text(at), c.span.clone())) }
            }
            _ => TypeAt { ty: None, kind: None, span: None },
        }
    }

    /// `defs`: the definition of the name at `offset`; empty if there is no name there, or it has no definition.
    pub fn defs(&self, at: FileRef, offset: usize) -> Vec<Definition> {
        let Some(target) = self.target_at(at, offset) else {
            return Vec::new();
        };
        self.definition(&target).into_iter().map(|d| self.render(d)).collect()
    }

    /// `refs`: the symbol at `offset` and every occurrence of it in the project, its definition included.
    /// `None` if there is no name at the position.
    pub fn refs(&self, at: FileRef, offset: usize) -> Option<References> {
        let target = self.target_at(at, offset)?;
        let def = self.definition(&target);
        let mut references: Vec<Reference> = self
            .occurrences
            .iter()
            .filter(|o| o.target == target)
            .map(|o| self.reference(o.file, o.span.clone()))
            .collect();
        if let Some(Def { file: Some(file), span: Some(span), .. }) = &def {
            let reference = self.reference(*file, span.clone());
            if !references.contains(&reference) {
                references.push(reference);
            }
        }
        references.sort_by(|a, b| {
            a.file
                .cmp(&b.file)
                .then(a.span.start.line.cmp(&b.span.start.line))
                .then(a.span.start.col.cmp(&b.span.start.col))
        });
        let symbol = match def {
            Some(d) => self.render(d),
            None => Definition { name: String::new(), kind: "unknown", file: None, span: None },
        };
        Some(References { symbol, references })
    }

    /// The package doc of the package with the import path `package`: the doc block of its file named after the
    /// package (`std/proc` has `proc.kl`), or of its first file. `None` if the package is unknown or has no such block.
    pub fn package_doc(&self, package: &str) -> Option<String> {
        let pkg = self.analysis.packages.iter().find(|p| p.name == package)?;
        let stem = package.rsplit('/').next().unwrap_or(package);
        let file = pkg
            .files
            .iter()
            .find(|f| Path::new(&f.path).file_stem().and_then(|s| s.to_str()) == Some(stem))
            .or_else(|| pkg.files.first())?;
        file_package_doc(&file.text)
    }

    /// `symbols`: the top-level items and tests of every package whose import path `include` accepts, in package
    /// (by import path), file and position order. The intrinsics of a standard package come last.
    pub fn symbols(&self, include: &dyn Fn(&str) -> bool) -> Vec<Symbol> {
        let mut packages: Vec<&CheckedPackage> = self.analysis.packages.iter().filter(|p| include(&p.name)).collect();
        packages.sort_by(|a, b| a.name.cmp(&b.name));
        let mut out = Vec::new();
        for pkg in packages {
            let texts = &pkg.model.texts;
            let mut global = pkg.item_base;
            for file in &pkg.files {
                let mut entries: Vec<(usize, Symbol)> = Vec::new();
                for item in &file.file.items {
                    let local = global - pkg.item_base;
                    let ty_text = texts.items.get(local).and_then(|t| t.ty.clone());
                    let symbol =
                        |name: &str, kind: &'static str, vis: &Visibility, ty: Option<String>, span: Range<usize>| {
                            let signature = signature_of(&file.text, span.start, kind, ty.as_deref());
                            Symbol {
                                name: name.to_string(),
                                package: pkg.name.clone(),
                                kind,
                                visibility: visibility_text(vis),
                                ty,
                                file: Some(file.path.clone()),
                                span: Some(span_of(&file.text, span.clone())),
                                doc: doc_above(&file.text, span.start),
                                signature,
                                // Every function of `std/math` runs on the GPU (a test in `kachel-ir` compiles each).
                                gpu: (kind == "fn" && pkg.name == "std/math").then_some(true),
                            }
                        };
                    match item {
                        Item::Fn(f) => {
                            entries.push((f.span.start, symbol(&f.name.name, "fn", &f.vis, ty_text, f.span.clone())))
                        }
                        Item::Let(l) => {
                            if let Pattern::Bind { name, .. } = &l.pattern {
                                entries
                                    .push((l.span.start, symbol(&name.name, "let", &l.vis, ty_text, l.span.clone())));
                            }
                        }
                        Item::Enum(en) => {
                            let mut head = format!("enum {}", en.name.name);
                            if !en.params.is_empty() {
                                let params: Vec<&str> = en.params.iter().map(|p| p.name.as_str()).collect();
                                head.push_str(&format!("[{}]", params.join(", ")));
                            }
                            entries.push((
                                en.span.start,
                                symbol(&en.name.name, "enum", &en.vis, Some(head), en.span.clone()),
                            ));
                            let variants = texts.items.get(local).map(|t| t.variants.clone()).unwrap_or_default();
                            for (tag, v) in en.variants.iter().enumerate() {
                                let ty = variants.get(tag).cloned();
                                let mut s = symbol(&v.name.name, "variant", &en.vis, ty, v.span.clone());
                                s.doc = None;
                                entries.push((v.span.start, s));
                            }
                        }
                        Item::Alias(a) => {
                            let body = file.text[a.body.span.clone()].to_string();
                            entries
                                .push((a.span.start, symbol(&a.name.name, "type", &a.vis, Some(body), a.span.clone())));
                        }
                    }
                    global += 1;
                }
                for test in &file.file.tests {
                    entries.push((
                        test.span.start,
                        Symbol {
                            name: test.name.clone(),
                            package: pkg.name.clone(),
                            kind: "test",
                            visibility: "local",
                            ty: None,
                            file: Some(file.path.clone()),
                            span: Some(span_of(&file.text, test.span.clone())),
                            doc: doc_above(&file.text, test.span.start),
                            signature: None,
                            gpu: None,
                        },
                    ));
                }
                entries.sort_by_key(|(start, _)| *start);
                out.extend(entries.into_iter().map(|(_, s)| s));
            }
            for (k, intrinsic) in kachel_std::intrinsics_of(&pkg.name).enumerate() {
                out.push(Symbol {
                    name: intrinsic.name.to_string(),
                    package: pkg.name.clone(),
                    kind: "fn",
                    visibility: if intrinsic.public { "pub" } else { "package" },
                    ty: texts.intrinsics.get(k).cloned(),
                    file: None,
                    span: None,
                    doc: Some(intrinsic.doc.to_string()),
                    signature: None,
                    gpu: (pkg.name == "std/math").then(|| intrinsic.native.runs_on_gpu()),
                });
            }
        }
        out
    }

    /// The name of an enum a package sees by a bare name: its own enum, else a prelude enum (SPEC 8).
    fn enum_by_name(&self, pkg: &CheckedPackage, name: &str) -> Option<usize> {
        let own = pkg.enums.iter().find(|e| e.name == name).map(|e| e.global);
        own.or_else(|| {
            let prelude = self.analysis.packages.iter().find(|p| p.name == PRELUDE_PATH)?;
            prelude.enums.iter().find(|e| e.name == name).map(|e| e.global)
        })
    }

    /// The import of file `file` that binds `name`.
    fn import_named(&self, at: FileRef, name: &str) -> Option<usize> {
        let file = &self.analysis.packages[at.package].files[at.file].file;
        file.imports.iter().position(|imp| import_name(imp) == name)
    }

    /// A name without a resolution (a qualifier): an import of the file, or an enum.
    fn qualifier(&mut self, at: FileRef, pkg: &CheckedPackage, name: &str, span: Range<usize>) {
        if let Some(decl) = self.import_named(at, name) {
            self.occurrences.push(Occurrence {
                file: at,
                span,
                target: Target::Import { package: at.package, file: at.file, decl },
            });
        } else if let Some(global) = self.enum_by_name(pkg, name) {
            self.occurrences.push(Occurrence { file: at, span, target: Target::Item(global) });
        }
    }

    fn index_item(&mut self, at: FileRef, global: usize, item: &Item, pkg: &CheckedPackage) {
        let local = global - pkg.item_base;
        let texts = &pkg.model.texts;
        match item {
            Item::Fn(f) => {
                self.occurrences.push(Occurrence { file: at, span: f.name.span.clone(), target: Target::Item(global) })
            }
            Item::Let(l) => {
                if let Pattern::Bind { name, .. } = &l.pattern {
                    self.occurrences.push(Occurrence {
                        file: at,
                        span: name.span.clone(),
                        target: Target::Item(global),
                    });
                    let ty = texts.items.get(local).and_then(|t| t.ty.clone());
                    self.candidates.push(Candidate { file: at, span: name.span.clone(), kind: "pattern", text: ty });
                }
            }
            Item::Enum(en) => {
                self.occurrences.push(Occurrence {
                    file: at,
                    span: en.name.span.clone(),
                    target: Target::Item(global),
                });
                for (tag, v) in en.variants.iter().enumerate() {
                    self.occurrences.push(Occurrence {
                        file: at,
                        span: v.name.span.clone(),
                        target: Target::Variant { enum_id: global, tag },
                    });
                }
            }
            Item::Alias(a) => {
                self.occurrences.push(Occurrence { file: at, span: a.name.span.clone(), target: Target::Item(global) })
            }
        }
        visit_item(item, &mut |v| self.visit(at, pkg, v));
    }

    /// Records the occurrences, candidates and declarations of one node.
    fn visit(&mut self, at: FileRef, pkg: &CheckedPackage, v: Node) {
        let texts = &pkg.model.texts;
        let node_text = |id: NodeId| texts.nodes.get(id.0 as usize).cloned().flatten();
        let pattern_text = |span: &Range<usize>| texts.patterns.get(&(at.file, span.start, span.end)).cloned();
        match v {
            Node::Expr(e) => {
                self.candidates.push(Candidate {
                    file: at,
                    span: e.span.clone(),
                    kind: "expression",
                    text: node_text(e.id),
                });
                self.expr_occurrences(at, pkg, e);
            }
            Node::Pattern(p) => match p {
                Pattern::Bind { name, id } => {
                    self.local_decl(at, *id, name.name.clone(), "local", name.span.clone());
                    self.candidates.push(Candidate {
                        file: at,
                        span: name.span.clone(),
                        kind: "pattern",
                        text: node_text(*id),
                    });
                }
                Pattern::Variant { qual, name, id, span, .. } => {
                    if let Some(Res::Variant { enum_id, tag }) = pkg.model.res.get(id.0 as usize).cloned().flatten() {
                        self.occurrences.push(Occurrence {
                            file: at,
                            span: name.span.clone(),
                            target: Target::Variant { enum_id, tag },
                        });
                    }
                    if let Some(q) = qual {
                        self.qualifier(at, pkg, &q.name, q.span.clone());
                    }
                    self.candidates.push(Candidate {
                        file: at,
                        span: span.clone(),
                        kind: "pattern",
                        text: pattern_text(span),
                    });
                }
                other => {
                    let span = other.span();
                    self.candidates.push(Candidate {
                        file: at,
                        span: span.clone(),
                        kind: "pattern",
                        text: pattern_text(&span),
                    });
                }
            },
            Node::Param(param) => {
                self.local_decl(at, param.id, param.name.name.clone(), "param", param.name.span.clone());
                self.candidates.push(Candidate {
                    file: at,
                    span: param.name.span.clone(),
                    kind: "pattern",
                    text: node_text(param.id),
                });
            }
            Node::VarName(name, id) => {
                self.local_decl(at, id, name.name.clone(), "local", name.span.clone());
                self.candidates.push(Candidate {
                    file: at,
                    span: name.span.clone(),
                    kind: "pattern",
                    text: node_text(id),
                });
            }
        }
    }

    fn local_decl(&mut self, at: FileRef, id: NodeId, name: String, kind: &'static str, span: Range<usize>) {
        let package = at.package;
        self.occurrences.push(Occurrence { file: at, span: span.clone(), target: Target::Local { package, id } });
        self.locals.insert((package, id), Decl { name, kind, file: at, span });
    }

    /// The occurrences of names in one expression: a resolved name or member, or a qualifier without a resolution.
    fn expr_occurrences(&mut self, at: FileRef, pkg: &CheckedPackage, e: &Expr) {
        let res = pkg.model.res.get(e.id.0 as usize).cloned().flatten();
        match &e.kind {
            ExprKind::Name(name) => match res {
                Some(r) => {
                    if let Some(target) = self.target_of(at.package, &r) {
                        self.occurrences.push(Occurrence { file: at, span: e.span.clone(), target });
                    }
                }
                None => self.qualifier(at, pkg, name, e.span.clone()),
            },
            ExprKind::Member { name, .. } => {
                if let Some(target) = res.and_then(|r| self.target_of(at.package, &r)) {
                    self.occurrences.push(Occurrence { file: at, span: name.span.clone(), target });
                }
            }
            _ => {}
        }
    }

    fn target_of(&self, package: usize, res: &Res) -> Option<Target> {
        match res {
            Res::Local(id) => Some(Target::Local { package, id: *id }),
            Res::Item(global) => Some(Target::Item(*global)),
            Res::Variant { enum_id, tag } => Some(Target::Variant { enum_id: *enum_id, tag: *tag }),
            Res::Builtin(_) | Res::Element(_) => None,
        }
    }

    /// The target of the occurrence that contains `offset` in `at`.
    fn target_at(&self, at: FileRef, offset: usize) -> Option<Target> {
        self.occurrences
            .iter()
            .find(|o| o.file == at && o.span.start <= offset && offset < o.span.end)
            .map(|o| o.target.clone())
    }

    /// The definition of a target: the package, file and span of its name.
    fn definition(&self, target: &Target) -> Option<Def> {
        match target {
            Target::Item(global) => self.item_definition(*global),
            Target::Variant { enum_id, tag } => {
                let (file, item) = self.item_by_global(*enum_id)?;
                let Item::Enum(en) = item else {
                    return None;
                };
                let v = en.variants.get(*tag)?;
                Some(Def {
                    name: v.name.name.clone(),
                    kind: "variant",
                    file: Some(file),
                    span: Some(v.name.span.clone()),
                })
            }
            Target::Local { package, id } => {
                let decl = self.locals.get(&(*package, *id))?;
                Some(Def {
                    name: decl.name.clone(),
                    kind: decl.kind,
                    file: Some(decl.file),
                    span: Some(decl.span.clone()),
                })
            }
            Target::Import { package, file, decl } => {
                let imp = &self.analysis.packages[*package].files[*file].file.imports[*decl];
                let (span, name) = match &imp.alias {
                    Some(alias) => (alias.span.clone(), alias.name.clone()),
                    None => (imp.path_span.clone(), import_name(imp)),
                };
                Some(Def {
                    name,
                    kind: "import",
                    file: Some(FileRef { package: *package, file: *file }),
                    span: Some(span),
                })
            }
        }
    }

    /// The definition of an item, or of an intrinsic of a standard package (which has no source).
    fn item_definition(&self, global: usize) -> Option<Def> {
        if let Some((file, item)) = self.item_by_global(global) {
            let (name, kind, span) = match item {
                Item::Fn(f) => (f.name.name.clone(), "fn", f.name.span.clone()),
                Item::Let(l) => match &l.pattern {
                    Pattern::Bind { name, .. } => (name.name.clone(), "let", name.span.clone()),
                    _ => return None,
                },
                Item::Enum(en) => (en.name.name.clone(), "enum", en.name.span.clone()),
                Item::Alias(a) => (a.name.name.clone(), "type", a.name.span.clone()),
            };
            return Some(Def { name, kind, file: Some(file), span: Some(span) });
        }
        let intrinsic = self.analysis.packages.iter().flat_map(|p| p.intrinsics.iter()).find(|i| i.global == global)?;
        Some(Def { name: intrinsic.name.clone(), kind: "fn", file: None, span: None })
    }

    /// The file and the item with the global id `global`.
    fn item_by_global(&self, global: usize) -> Option<(FileRef, &'a Item)> {
        let analysis = self.analysis;
        for (p, pkg) in analysis.packages.iter().enumerate() {
            let Some(mut index) = global.checked_sub(pkg.item_base) else {
                continue;
            };
            for (f, file) in pkg.files.iter().enumerate() {
                if index < file.file.items.len() {
                    return Some((FileRef { package: p, file: f }, &file.file.items[index]));
                }
                index -= file.file.items.len();
            }
        }
        None
    }

    fn reference(&self, file: FileRef, span: Range<usize>) -> Reference {
        Reference { file: self.path(file).to_string(), span: span_of(self.text(file), span) }
    }

    fn render(&self, d: Def) -> Definition {
        Definition {
            name: d.name,
            kind: d.kind,
            file: d.file.map(|f| self.path(f).to_string()),
            span: match (d.file, d.span) {
                (Some(f), Some(span)) => Some(span_of(self.text(f), span)),
                _ => None,
            },
        }
    }
}

/// The name an import binds: its alias, else the last segment of its path.
fn import_name(imp: &kachel_syntax::ast::Import) -> String {
    match &imp.alias {
        Some(alias) => alias.name.clone(),
        None => imp.path.rsplit('/').find(|s| !s.is_empty()).unwrap_or(&imp.path).to_string(),
    }
}

fn visibility_text(vis: &Visibility) -> &'static str {
    match vis {
        Visibility::Pub => "pub",
        Visibility::Package => "package",
        Visibility::Local => "local",
    }
}

/// The `---` comment lines directly above the item that starts at `start`, without their prefix, joined by newlines.
fn doc_above(text: &str, start: usize) -> Option<String> {
    let mut lines = Vec::new();
    let mut line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
    while line_start > 0 {
        let line_end = line_start - 1;
        let prev_start = text[..line_end].rfind('\n').map_or(0, |i| i + 1);
        let line = text[prev_start..line_end].trim();
        if !line.starts_with("---") {
            break;
        }
        lines.push(doc_text(line).to_string());
        line_start = prev_start;
    }
    if lines.is_empty() {
        None
    } else {
        lines.reverse();
        Some(lines.join("\n"))
    }
}

/// The text of a `---` line: the line without its marker and the space after it.
fn doc_text(line: &str) -> &str {
    line.strip_prefix("--- ").or_else(|| line.strip_prefix("---")).unwrap_or("")
}

/// The signature line of an item at byte offset `start`: its source line from the keyword on, without the value of a
/// `let`. An enum's signature is its head (`enum Option[a]`, the type text). Variants and intrinsics have none.
fn signature_of(text: &str, start: usize, kind: &str, ty: Option<&str>) -> Option<String> {
    match kind {
        "enum" => ty.map(str::to_string),
        "fn" | "let" | "type" => {
            let line = text.get(start..)?.lines().next()?.trim_end();
            let line = if kind == "let" { line.split(" = ").next().unwrap_or(line) } else { line };
            Some(line.to_string())
        }
        _ => None,
    }
}

/// The package doc of one file (SPEC 11.1, `kachel doc`): the first block of `---` lines that is followed by a blank
/// line and not by an item, so it is not the doc of the item below it. Its text is the lines joined with `\n`.
pub fn file_package_doc(text: &str) -> Option<String> {
    let mut block: Vec<&str> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("---") {
            block.push(doc_text(trimmed));
        } else {
            if !block.is_empty() && trimmed.is_empty() {
                return Some(block.join("\n"));
            }
            block.clear();
        }
    }
    None
}

/// Parses a `FILE:LINE:COL` argument. The line and the column are positive numbers; the file is everything before
/// the last two colons. Anything else is E0004.
pub fn parse_position(arg: &str) -> Result<(String, Pos), Diagnostic> {
    let number = |s: &str| s.parse::<usize>().ok().filter(|n| *n > 0);
    let mut parts = arg.rsplitn(3, ':');
    let parsed = match (parts.next(), parts.next(), parts.next()) {
        (Some(col), Some(line), Some(file)) if !file.is_empty() => match (number(line), number(col)) {
            (Some(line), Some(col)) => Some((file.to_string(), Pos { line, col })),
            _ => None,
        },
        _ => None,
    };
    parsed.ok_or_else(|| Diagnostic {
        code: "E0004".into(),
        severity: Severity::Error,
        message: format!("malformed position `{arg}`: expected FILE:LINE:COL with positive numbers"),
        file: arg.to_string(),
        span: span_of("", 0..0),
        labels: vec![],
        notes: vec![],
        fixes: vec![],
    })
}

/// The byte offset of a position in `text`, which is the text of `file`. A line or column outside the file is E0003.
/// A column may be one past the last character of its line (the line break).
pub fn offset_of(file: &str, text: &str, pos: Pos) -> Result<usize, Diagnostic> {
    let lines: Vec<&str> = text.split('\n').collect();
    let count = if text.ends_with('\n') { lines.len() - 1 } else { lines.len() };
    let outside = |message: String| Diagnostic {
        code: "E0003".into(),
        severity: Severity::Error,
        message,
        file: file.to_string(),
        span: Span { start: pos, end: pos },
        labels: vec![],
        notes: vec![],
        fixes: vec![],
    };
    if pos.line == 0 || pos.col == 0 {
        return Err(outside(format!("position {}:{} is outside the file", pos.line, pos.col)));
    }
    if pos.line > count {
        return Err(outside(format!("line {} is outside the file, which has {count} lines", pos.line)));
    }
    let start: usize = lines[..pos.line - 1].iter().map(|l| l.len() + 1).sum();
    let line = lines[pos.line - 1];
    let len = line.chars().count();
    if pos.col > len + 1 {
        return Err(outside(format!("column {} is outside line {}, which has {len} characters", pos.col, pos.line)));
    }
    let within = line.char_indices().nth(pos.col - 1).map_or(line.len(), |(i, _)| i);
    Ok(start + within)
}

#[cfg(test)]
mod tests {
    use super::{file_package_doc, signature_of};

    #[test]
    fn package_doc_is_the_block_followed_by_a_blank_line_and_not_the_doc_of_an_item() {
        let text = "-- maintainer header\n\n--- The package.\n--- Second line.\n\n--- Item doc.\npub fn f(): int\n";
        assert_eq!(file_package_doc(text).as_deref(), Some("The package.\nSecond line."));
    }

    #[test]
    fn a_doc_block_directly_above_an_item_is_not_a_package_doc() {
        let text = "--- Item doc.\npub fn f(): int\n  1\nend\n";
        assert_eq!(file_package_doc(text), None);
    }

    #[test]
    fn a_let_signature_leaves_out_its_value_and_a_fn_signature_is_its_line() {
        let text = "let defaults: Options = {stdin = \"\"}\nfn run(argv: [string]): int\n";
        assert_eq!(signature_of(text, 0, "let", None).as_deref(), Some("let defaults: Options"));
        assert_eq!(
            signature_of(text, text.find("fn run").unwrap(), "fn", None).as_deref(),
            Some("fn run(argv: [string]): int")
        );
    }
}
