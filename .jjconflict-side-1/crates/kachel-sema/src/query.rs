//! The queries of `kachel query` (SPEC 11.1, ADR 0010): the type at a position, the symbols of packages, the
//! definition of a name and its references. They are functions over the `Analysis` of a project; the CLI parses the
//! arguments and prints the results. A project with errors still answers, also in a
//! package with a syntax error (ADR 0087).

use crate::elements::{element_props, PropTy};
use crate::nodes::{visit_item, visit_test, Node};
use crate::{Analysis, CheckedPackage, ElementRef, ItemText, Res};
use kachel_diag::{span_of, Diagnostic, Pos, Severity, Span};
use kachel_std::PRELUDE_PATH;
use kachel_syntax::ast::{
    ElementEntry, EnumItem, Expr, ExprKind, FieldInit, Item, NodeId, Pattern, Stmt, Visibility, COMPONENT_PARAM,
};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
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
pub(crate) enum Target {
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

/// What `hover` shows for a name or an expression: the signature (or the type), the doc of the item if it has one, the
/// import path of the package the item is in (if it is not the package of the file), and the span of the name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HoverAt {
    pub signature: String,
    pub doc: Option<String>,
    pub package: Option<String>,
    pub span: Span,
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
    pub(crate) analysis: &'a Analysis,
    occurrences: Vec<Occurrence>,
    candidates: Vec<Candidate>,
    locals: HashMap<(usize, NodeId), Decl>,
    /// The names that have no occurrence but a hover: built-in functions, built-in elements and element props.
    named: Vec<Named>,
    shorthands: Shorthands,
}

/// The names that are a label and a value at once: `{text}` is `{text = text}`, and so is `text` in an element.
#[derive(Default)]
struct Shorthands {
    /// The places where such a name can be written out, in records, record patterns and elements.
    spans: Vec<(FileRef, Range<usize>)>,
    /// The props of components that are set by a bare name. The name at the place is the value; this is the label.
    props: Vec<Occurrence>,
    /// The bare names in elements that are children.
    children: Vec<(FileRef, usize)>,
    /// The props in the heads of the components, where a name is the declaration and no shorthand.
    heads: HashSet<(usize, usize, usize)>,
}

/// A name without an occurrence (see `Query::named`): its span and what `hover` shows for it. `builtin` is the kind of
/// a built-in function or element (`function`, `element`), which has no source; a prop of an element has none.
struct Named {
    file: FileRef,
    span: Range<usize>,
    signature: String,
    builtin: Option<&'static str>,
}

/// Where the name at an offset is defined, as `Query::place_at` answers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// A definition in the analysed files: the file and the byte span of its name.
    Source { file: FileRef, span: Range<usize> },
    /// A function of a standard package that Kachel implements in Rust, qualified by its package (`str.len`).
    Intrinsic(String),
    /// A built-in function or element (`Row`), of the kind `function` or `element`.
    BuiltIn { name: String, kind: &'static str },
    /// There is no definition to show.
    Nothing,
}

/// One item of a file for `outline`: an item, a test, or a variant of an enum (as its child). `kind` is one of `fn`,
/// `component`, `let`, `enum`, `variant`, `type`, `test`. `span` is the whole item, `name_span` its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outline {
    pub name: String,
    pub kind: &'static str,
    pub span: Range<usize>,
    pub name_span: Range<usize>,
    pub children: Vec<Outline>,
}

impl<'a> Query<'a> {
    pub fn new(analysis: &'a Analysis) -> Query<'a> {
        let mut q = Query {
            analysis,
            occurrences: Vec::new(),
            candidates: Vec::new(),
            locals: HashMap::new(),
            named: Vec::new(),
            shorthands: Shorthands::default(),
        };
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
            for (&(f, _), used) in &pkg.model.type_uses {
                let file = FileRef { package: p, file: f };
                q.occurrences.push(Occurrence { file, span: used.name.clone(), target: Target::Item(used.global) });
                if let Some(qual) = &used.qual {
                    q.qualifier(file, pkg, &pkg.files[f].text[qual.clone()], qual.clone());
                }
            }
        }
        q
    }

    /// The file of the analysed project at `path` (canonical or not), if it was checked.
    pub fn locate(&self, path: &Path) -> Option<FileRef> {
        let wanted = crate::load::canonical(path)?;
        for (p, pkg) in self.analysis.packages.iter().enumerate() {
            for (f, file) in pkg.files.iter().enumerate() {
                if crate::load::canonical(&file.disk_path).as_ref() == Some(&wanted) {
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

    /// `hover`: what the editor shows for the name or expression at `offset`. A name with a target shows its
    /// signature (`hover_target`), a built-in function, element or prop shows what its `named` entry says, and any
    /// other expression shows its type. `None` if there is nothing to show.
    pub fn hover(&self, at: FileRef, offset: usize) -> Option<HoverAt> {
        let inside = |span: &Range<usize>| span.start <= offset && offset < span.end;
        if let Some(o) = self.occurrences.iter().find(|o| o.file == at && inside(&o.span)) {
            return self.hover_target(at, &o.target, o.span.clone());
        }
        if let Some(n) = self.named.iter().find(|n| n.file == at && inside(&n.span)) {
            let span = span_of(self.text(at), n.span.clone());
            return Some(HoverAt { signature: n.signature.clone(), doc: None, package: None, span });
        }
        let ty = self.type_at(at, offset);
        let (Some(signature), Some(span)) = (ty.ty, ty.span) else {
            return None;
        };
        Some(HoverAt { signature, doc: None, package: None, span })
    }

    /// The hover of a name with a target: the signature of the definition, its doc, and the import path of its package
    /// if that is another package than the one of the file `at`.
    pub(crate) fn hover_target(&self, at: FileRef, target: &Target, span: Range<usize>) -> Option<HoverAt> {
        let (signature, doc, package) = match target {
            Target::Item(global) => match self.item_by_global(*global) {
                Some((file, item)) => {
                    let (signature, doc) = self.item_hover(*global, file, item);
                    (signature, doc, file.package)
                }
                None => self.intrinsic_hover(*global)?,
            },
            Target::Variant { enum_id, tag } => {
                let (file, item) = self.item_by_global(*enum_id)?;
                let Item::Enum(en) = item else {
                    return None;
                };
                let variant = &en.variants.get(*tag)?.name.name;
                let ctor = self.item_text(file.package, *enum_id).and_then(|t| t.variants.get(*tag));
                let name = format!("{}.{variant}", en.name.name);
                (typed(&name, ctor.map(String::as_str)), None, file.package)
            }
            Target::Local { package, id } => {
                let decl = self.locals.get(&(*package, *id))?;
                let ty = self.analysis.packages[*package].model.texts.nodes.get(id.0 as usize).cloned().flatten();
                (typed(&decl.name, ty.as_deref()), None, *package)
            }
            Target::Import { package, file, decl } => {
                let imp = &self.analysis.packages[*package].files[*file].file.imports[*decl];
                (format!("import \"{}\"", imp.path), self.package_doc(&imp.path), *package)
            }
        };
        let package = (package != at.package).then(|| self.analysis.packages[package].name.clone());
        Some(HoverAt { signature, doc, package, span: span_of(self.text(at), span) })
    }

    /// The signature and the doc of the item with the global id `global`, which is in `file`. A function shows its
    /// source signature if the source writes all its types (and every component), else its inferred type; a `let`
    /// shows its inferred type, package state also its keyword; an enum its head and its variants, one per line; an alias
    /// its declaration.
    fn item_hover(&self, global: usize, file: FileRef, item: &Item) -> (String, Option<String>) {
        let text = self.text(file);
        let inferred = self.item_text(file.package, global).and_then(|t| t.ty.clone());
        match item {
            Item::Fn(f) => {
                let written = f.component.is_some() || (f.ret.is_some() && f.params.iter().all(|p| p.ty.is_some()));
                let signature = if written {
                    one_line(&text[f.span.start..f.sig_end])
                } else {
                    typed(&f.name.name, inferred.as_deref())
                };
                (signature, doc_above(text, f.span.start))
            }
            Item::Let(l) => {
                let name = match &l.pattern {
                    Pattern::Bind { name, .. } => name.name.as_str(),
                    _ => "",
                };
                let shown = typed(name, inferred.as_deref());
                // Package state says so: it is read like a `let`, but it changes.
                let signature = if l.reactive.is_some() { format!("{} {shown}", l.keyword()) } else { shown };
                (signature, doc_above(text, l.span.start))
            }
            Item::Enum(en) => {
                let ctors = self.item_text(file.package, global).map(|t| t.variants.clone()).unwrap_or_default();
                let mut lines = vec![enum_head(en)];
                for (tag, v) in en.variants.iter().enumerate() {
                    lines.push(typed(&format!("  {}", v.name.name), ctors.get(tag).map(String::as_str)));
                }
                (lines.join("\n"), doc_above(text, en.span.start))
            }
            Item::Alias(a) => (one_line(&text[a.span.clone()]), doc_above(text, a.span.start)),
        }
    }

    /// The signature and the doc of an intrinsic of a standard package, which has no source: `fn name: TYPE`, its doc
    /// from the intrinsic table, and the index of its package.
    fn intrinsic_hover(&self, global: usize) -> Option<(String, Option<String>, usize)> {
        for (p, pkg) in self.analysis.packages.iter().enumerate() {
            if let Some((k, intrinsic)) = pkg.intrinsics.iter().enumerate().find(|(_, i)| i.global == global) {
                let ty = pkg.model.texts.intrinsics.get(k).map(String::as_str);
                let doc =
                    kachel_std::intrinsics_of(&pkg.name).find(|i| i.name == intrinsic.name).map(|i| i.doc.to_string());
                return Some((format!("fn {}", typed(&intrinsic.name, ty)), doc, p));
            }
        }
        None
    }

    /// The type texts of the item with the global id `global` in package `package`.
    fn item_text(&self, package: usize, global: usize) -> Option<&ItemText> {
        let pkg = &self.analysis.packages[package];
        pkg.model.texts.items.get(global.checked_sub(pkg.item_base)?)
    }

    /// The text of a file of the analysis: the unsaved text if the file is open in the language server.
    pub fn source(&self, at: FileRef) -> &str {
        self.text(at)
    }

    /// The path on disk of a file (empty for an embedded standard file, which has none).
    pub fn disk_path(&self, at: FileRef) -> &Path {
        &self.analysis.packages[at.package].files[at.file].disk_path
    }

    /// Whether a file is an embedded standard file (it has no path on disk).
    pub fn embedded(&self, at: FileRef) -> bool {
        self.disk_path(at).as_os_str().is_empty()
    }

    /// Every file of the analysis, the embedded ones included, in package and file order.
    pub fn files(&self) -> Vec<FileRef> {
        let mut out = Vec::new();
        for (p, pkg) in self.analysis.packages.iter().enumerate() {
            out.extend((0..pkg.files.len()).map(|f| FileRef { package: p, file: f }));
        }
        out
    }

    /// `place_at`: where the name at `offset` is defined. A name that Kachel implements itself answers with its kind,
    /// so an editor can say so instead of jumping nowhere.
    pub fn place_at(&self, at: FileRef, offset: usize) -> Place {
        if let Some(target) = self.target_at(at, offset) {
            return match self.definition(&target) {
                Some(Def { file: Some(file), span: Some(span), .. }) => Place::Source { file, span },
                Some(Def { file: None, .. }) => match target {
                    Target::Item(global) => self.intrinsic_name(global).map_or(Place::Nothing, Place::Intrinsic),
                    _ => Place::Nothing,
                },
                _ => Place::Nothing,
            };
        }
        let inside = |span: &Range<usize>| span.start <= offset && offset < span.end;
        match self.named.iter().find(|n| n.file == at && inside(&n.span)) {
            Some(Named { builtin: Some(kind), span, file, .. }) => {
                let name = span_text(self.text(*file), span);
                Place::BuiltIn { name, kind }
            }
            _ => Place::Nothing,
        }
    }

    /// The name of an intrinsic qualified by the last segment of its package (`str.len`).
    fn intrinsic_name(&self, global: usize) -> Option<String> {
        self.analysis.packages.iter().find_map(|pkg| {
            let intrinsic = pkg.intrinsics.iter().find(|i| i.global == global)?;
            let stem = pkg.name.rsplit('/').next().unwrap_or(&pkg.name);
            Some(format!("{stem}.{}", intrinsic.name))
        })
    }

    /// `references_at`: the byte spans of every occurrence of the symbol at `offset`, with the declaration if
    /// `include_declaration`. `None` if there is no name at the offset.
    pub fn references_at(
        &self,
        at: FileRef,
        offset: usize,
        include_declaration: bool,
    ) -> Option<Vec<(FileRef, Range<usize>)>> {
        let target = self.target_at(at, offset)?;
        let declaration = match self.definition(&target) {
            Some(Def { file: Some(file), span: Some(span), .. }) => Some((file, span)),
            _ => None,
        };
        let mut found = self.occurrences_of(&target);
        if let Some(declaration) = declaration {
            found.retain(|occurrence| *occurrence != declaration);
            if include_declaration {
                found.push(declaration);
            }
        }
        Some(found)
    }

    /// `outline`: the items, tests and enum variants of a file, in source order, as `documentSymbol` lists them.
    pub fn outline(&self, at: FileRef) -> Vec<Outline> {
        let file = &self.analysis.packages[at.package].files[at.file].file;
        let mut out = Vec::new();
        for item in &file.items {
            out.push(match item {
                Item::Fn(f) => {
                    let kind = if f.component.is_some() { "component" } else { "fn" };
                    outline_of(&f.name.name, kind, f.span.clone(), f.name.span.clone())
                }
                Item::Let(l) => match &l.pattern {
                    Pattern::Bind { name, .. } => {
                        outline_of(&name.name, l.keyword(), l.span.clone(), name.span.clone())
                    }
                    _ => continue,
                },
                Item::Enum(en) => {
                    let mut o = outline_of(&en.name.name, "enum", en.span.clone(), en.name.span.clone());
                    o.children = en
                        .variants
                        .iter()
                        .map(|v| outline_of(&v.name.name, "variant", v.span.clone(), v.name.span.clone()))
                        .collect();
                    o
                }
                Item::Alias(a) => outline_of(&a.name.name, "type", a.span.clone(), a.name.span.clone()),
            });
        }
        for test in &file.tests {
            out.push(outline_of(&test.name, "test", test.span.clone(), test.name_span.clone()));
        }
        out.sort_by_key(|o| o.span.start);
        out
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
        let mut references: Vec<Reference> =
            self.occurrences_of(&target).into_iter().map(|(file, span)| self.reference(file, span)).collect();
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
        let mut packages: Vec<&CheckedPackage> =
            self.analysis.packages.iter().map(|p| &**p).filter(|p| include(&p.name)).collect();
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
                                let kind = l.keyword();
                                entries.push((l.span.start, symbol(&name.name, kind, &l.vis, ty_text, l.span.clone())));
                            }
                        }
                        Item::Enum(en) => {
                            entries.push((
                                en.span.start,
                                symbol(&en.name.name, "enum", &en.vis, Some(enum_head(en)), en.span.clone()),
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
    pub(crate) fn enum_by_name(&self, pkg: &CheckedPackage, name: &str) -> Option<usize> {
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
                self.occurrences.push(Occurrence { file: at, span: f.name.span.clone(), target: Target::Item(global) });
                let props = f.component.iter().flat_map(|c| &c.props);
                self.shorthands.heads.extend(props.map(|p| (at.package, at.file, p.name.span.start)));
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
                    if let Pattern::Record { fields, .. } = other {
                        for field in fields.iter().filter(|f| f.pattern.span() == f.name.span) {
                            if !self.shorthands.heads.contains(&(at.package, at.file, field.name.span.start)) {
                                self.shorthands.spans.push((at, field.name.span.clone()));
                            }
                        }
                    }
                    let span = other.span();
                    self.candidates.push(Candidate {
                        file: at,
                        span: span.clone(),
                        kind: "pattern",
                        text: pattern_text(&span),
                    });
                }
            },
            Node::Stmt(_) => {}
            // The hidden parameter of a component spans its whole head and has no name in the source.
            Node::Param(param) if param.name.name == COMPONENT_PARAM => {}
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

    /// The local names declared in a file: the target, the name, its kind and the start of its declaration.
    pub(crate) fn local_decls(&self, at: FileRef) -> impl Iterator<Item = (Target, String, &'static str, usize)> + '_ {
        self.locals.iter().filter(move |(_, decl)| decl.file == at).map(|(&(package, id), decl)| {
            (Target::Local { package, id }, decl.name.clone(), decl.kind, decl.span.start)
        })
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
            ExprKind::Record(fields) | ExprKind::RecordUpdate { fields, .. } => {
                let short = fields.iter().filter(|f| f.value.span == f.name.span);
                self.shorthands.spans.extend(short.map(|f| (at, f.name.span.clone())));
            }
            ExprKind::Name(name) if name == COMPONENT_PARAM => {}
            ExprKind::Element { qual, name, entries } => {
                match &res {
                    Some(Res::Element(ElementRef::Component(global))) => self.occurrences.push(Occurrence {
                        file: at,
                        span: name.span.clone(),
                        target: Target::Item(*global),
                    }),
                    Some(Res::Element(_)) => self.named.push(Named {
                        file: at,
                        span: name.span.clone(),
                        signature: format!("element {}", name.name),
                        builtin: Some("element"),
                    }),
                    _ => {}
                }
                if let Some(q) = qual {
                    self.qualifier(at, pkg, &q.name, q.span.clone());
                }
                self.bare_entries(at, &res, entries);
                let mut props = Vec::new();
                prop_entries(entries, &mut props);
                for prop in props {
                    let (name, span) = (&prop.name.name, prop.name.span.clone());
                    match &res {
                        // The prop of a component is a use of the name in the component's head.
                        Some(Res::Element(ElementRef::Component(global))) => {
                            if let Some(target) = self.component_prop(*global, name) {
                                self.occurrences.push(Occurrence { file: at, span, target });
                            }
                        }
                        Some(Res::Element(element)) => {
                            if let Some(spec) = element_props(*element).iter().find(|s| s.name == name) {
                                let signature = typed(name, Some(&prop_text(spec.ty)));
                                self.named.push(Named { file: at, span, signature, builtin: None });
                            }
                        }
                        _ => {}
                    }
                }
            }
            ExprKind::Name(name) => match res {
                Some(Res::Builtin(builtin)) => {
                    let ty = pkg.model.texts.nodes.get(e.id.0 as usize).cloned().flatten();
                    self.named.push(Named {
                        file: at,
                        span: e.span.clone(),
                        signature: typed(builtin.name(), ty.as_deref()),
                        builtin: Some("function"),
                    });
                }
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

    /// The bare names among the entries of an element: a prop of that name, or a child (SPEC 10.1).
    fn bare_entries(&mut self, at: FileRef, element: &Option<Res>, entries: &[ElementEntry]) {
        for entry in entries {
            let ElementEntry::Bare(Expr { kind: ExprKind::Name(name), span, .. }) = entry else { continue };
            let is_prop = match element {
                Some(Res::Element(ElementRef::Component(global))) => {
                    let target = self.component_prop(*global, name);
                    let label = target.map(|target| Occurrence { file: at, span: span.clone(), target });
                    self.shorthands.props.extend(label);
                    self.shorthands.props.last().is_some_and(|o| o.file == at && o.span == *span)
                }
                Some(Res::Element(element)) => element_props(*element).iter().any(|p| p.name == name),
                _ => false,
            };
            if is_prop {
                self.shorthands.spans.push((at, span.clone()));
            } else {
                self.shorthands.children.push((at, span.start));
            }
        }
    }

    /// Every place of `target`, without its declaration if that is an import.
    pub(crate) fn occurrences_of(&self, target: &Target) -> Vec<(FileRef, Range<usize>)> {
        let all = self.occurrences.iter().chain(&self.shorthands.props);
        let mut found: Vec<(FileRef, Range<usize>)> = Vec::new();
        for o in all.filter(|o| o.target == *target) {
            // The prop of a component that hands it on to itself (`Tree { depth }`) is the label and the value.
            if !self.shorthands.props.iter().any(|p| p.file == o.file && p.span == o.span)
                || !found.contains(&(o.file, o.span.clone()))
            {
                found.push((o.file, o.span.clone()));
            }
        }
        found
    }

    /// Every occurrence of a name: its file, its start, whether it is the label of a shorthand, and its target.
    pub(crate) fn all_occurrences(&self) -> impl Iterator<Item = (FileRef, usize, bool, &Target)> + '_ {
        let labels = self.shorthands.props.iter().map(|o| (o.file, o.span.start, true, &o.target));
        self.occurrences.iter().map(|o| (o.file, o.span.start, false, &o.target)).chain(labels)
    }

    /// The names without a target whose meaning a rename can change: built-in functions and elements, and the bare names
    /// that are children of an element (a new name can make them a prop).
    pub(crate) fn unnamed_uses(&self) -> impl Iterator<Item = (FileRef, usize, String)> + '_ {
        let built_in = self.named.iter().filter_map(|n| {
            let name = span_text(self.text(n.file), &n.span);
            n.builtin.map(|kind| (n.file, n.span.start, format!("{kind} {name}")))
        });
        built_in.chain(self.shorthands.children.iter().map(|&(file, start)| (file, start, "child".to_string())))
    }

    /// Whether the name at `span` is a shorthand with `target` as its label, and as its value.
    pub(crate) fn shorthand_at(&self, at: FileRef, span: &Range<usize>, target: &Target) -> (bool, bool) {
        if !self.shorthands.spans.iter().any(|(file, s)| *file == at && s == span) {
            return (false, false);
        }
        let is = |o: &Occurrence| o.file == at && o.span == *span && o.target == *target;
        (self.shorthands.props.iter().any(is), self.occurrences.iter().any(is))
    }

    /// The target of the name at `offset` and the span of the name.
    pub(crate) fn occurrence_at(&self, at: FileRef, offset: usize) -> Option<(Target, Range<usize>)> {
        let found = self.occurrences.iter().find(|o| o.file == at && o.span.contains(&offset))?;
        Some((found.target.clone(), found.span.clone()))
    }

    /// Where `target` is defined (`Place::Nothing` for a name without a source).
    pub(crate) fn target_place(&self, target: &Target) -> Place {
        match self.definition(target) {
            Some(Def { file: Some(file), span: Some(span), .. }) => Place::Source { file, span },
            _ => Place::Nothing,
        }
    }

    /// Whether the name at `offset` is a property of a built-in element.
    pub(crate) fn built_in_prop(&self, at: FileRef, offset: usize) -> bool {
        self.named.iter().any(|n| n.file == at && n.builtin.is_none() && n.span.contains(&offset))
    }

    /// The binding of the prop `name` in the head of the component with the global id `global`: the parser makes the head's
    /// record pattern the first statement of the body.
    pub(crate) fn component_prop(&self, global: usize, name: &str) -> Option<Target> {
        let (file, Item::Fn(component)) = self.item_by_global(global)? else {
            return None;
        };
        let Some(Stmt::Let { pattern: Pattern::Record { fields, .. }, .. }) = component.body.stmts.first() else {
            return None;
        };
        let field = fields.iter().find(|f| f.name.name == name)?;
        let Pattern::Bind { id, .. } = &field.pattern else {
            return None;
        };
        Some(Target::Local { package: file.package, id: *id })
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
    pub(crate) fn target_at(&self, at: FileRef, offset: usize) -> Option<Target> {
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
                    Pattern::Bind { name, .. } => (name.name.clone(), l.keyword(), name.span.clone()),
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
    pub(crate) fn item_by_global(&self, global: usize) -> Option<(FileRef, &'a Item)> {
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
pub(crate) fn import_name(imp: &kachel_syntax::ast::Import) -> String {
    match &imp.alias {
        Some(alias) => alias.name.clone(),
        None => imp.path.rsplit('/').find(|s| !s.is_empty()).unwrap_or(&imp.path).to_string(),
    }
}

fn outline_of(name: &str, kind: &'static str, span: Range<usize>, name_span: Range<usize>) -> Outline {
    Outline { name: name.to_string(), kind, span, name_span, children: Vec::new() }
}

fn span_text(text: &str, span: &Range<usize>) -> String {
    text[span.clone()].to_string()
}

/// `name: TYPE`, or the name alone if its type is not known.
pub(crate) fn typed(name: &str, ty: Option<&str>) -> String {
    match ty {
        Some(ty) => format!("{name}: {ty}"),
        None => name.to_string(),
    }
}

/// The text of a source span with every run of white space turned into one space, so a signature that is written
/// over several lines is one line.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The head of an enum as the signature shows it: `enum Option[a]`.
fn enum_head(en: &EnumItem) -> String {
    let mut head = format!("enum {}", en.name.name);
    if !en.params.is_empty() {
        let params: Vec<&str> = en.params.iter().map(|p| p.name.as_str()).collect();
        head.push_str(&format!("[{}]", params.join(", ")));
    }
    head
}

/// The type of a built-in prop, as the hover shows it.
pub(crate) fn prop_text(ty: PropTy) -> String {
    match ty {
        PropTy::Str => "string".into(),
        PropTy::Bool => "bool".into(),
        PropTy::Length => "Length".into(),
        PropTy::Handler => "fn() -> ()".into(),
        PropTy::KeyHandler => "fn({key, text, ctrl, alt, shift, super}) -> bool".into(),
        PropTy::HoverHandler => "fn(bool) -> ()".into(),
        PropTy::TextHandler => "fn(string)".into(),
        PropTy::DragHandler => "fn({dx, dy, phase, x, y}) -> ()".into(),
        PropTy::WheelHandler => "fn({dx, dy}) -> ()".into(),
        PropTy::LoadHandler => "fn(Result[(), string]) -> ()".into(),
        PropTy::Enum(name) => name.into(),
        PropTy::Paints => "[Paint]".into(),
        PropTy::Int => "int".into(),
        PropTy::Color => "Color".into(),
        PropTy::Float => "float".into(),
        PropTy::Modifier => "{...}".into(),
    }
}

/// The props of an element's entries, those of `if`, `for` and `match` entries included.
fn prop_entries<'e>(entries: &'e [ElementEntry], out: &mut Vec<&'e FieldInit>) {
    for entry in entries {
        match entry {
            ElementEntry::Prop(field) => out.push(field),
            ElementEntry::If { branches, otherwise } => {
                for (_, body) in branches {
                    prop_entries(body, out);
                }
                if let Some(body) = otherwise {
                    prop_entries(body, out);
                }
            }
            ElementEntry::For { body, .. } => prop_entries(body, out),
            ElementEntry::Match { arms, .. } => {
                for arm in arms {
                    prop_entries(std::slice::from_ref(&arm.body), out);
                }
            }
            ElementEntry::Bare(_) | ElementEntry::Child(_) => {}
        }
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
/// `let` or of package state. An enum's signature is its head (`enum Option[a]`, the type text). Variants and intrinsics
/// have none.
fn signature_of(text: &str, start: usize, kind: &str, ty: Option<&str>) -> Option<String> {
    match kind {
        "enum" => ty.map(str::to_string),
        "fn" | "type" => Some(declaration_lines(text.get(start..)?)),
        "let" | "state" | "derived" => {
            let line = text.get(start..)?.lines().next()?.trim_end();
            Some(line.split(" = ").next().unwrap_or(line).to_string())
        }
        _ => None,
    }
}

/// The lines of a declaration from its first line to the line where its brackets close (a record type or a signature that
/// spans lines); a declaration that closes on its first line is that line.
fn declaration_lines(rest: &str) -> String {
    let mut depth: i32 = 0;
    let mut lines = Vec::new();
    for line in rest.lines() {
        let line = line.trim_end();
        for c in line.chars() {
            match c {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth -= 1,
                _ => {}
            }
        }
        lines.push(line);
        if depth <= 0 {
            break;
        }
    }
    lines.join("\n")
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
    fn a_declaration_that_spans_lines_is_printed_up_to_the_line_that_closes_it() {
        let record =
            "pub type Device = {id: string, known: bool,\n  connected: bool, battery: Option[int]}\n\nfn next(): int\n";
        assert_eq!(
            signature_of(record, 0, "type", None).as_deref(),
            Some("pub type Device = {id: string, known: bool,\n  connected: bool, battery: Option[int]}")
        );
        let f = "pub fn join(name: string,\n  password: string): ()\n  print(name)\nend\n";
        assert_eq!(
            signature_of(f, 0, "fn", None).as_deref(),
            Some("pub fn join(name: string,\n  password: string): ()")
        );
    }

    #[test]
    fn a_let_signature_leaves_out_its_value_and_a_fn_signature_is_its_line() {
        let text = "let defaults: Options = {stdin = \"\"}\nfn run(argv: [string]): int\n";
        assert_eq!(signature_of(text, 0, "let", None).as_deref(), Some("let defaults: Options"));
        let state = "state dark: bool = true\n";
        assert_eq!(signature_of(state, 0, "state", None).as_deref(), Some("state dark: bool"));
        assert_eq!(
            signature_of(text, text.find("fn run").unwrap(), "fn", None).as_deref(),
            Some("fn run(argv: [string]): int")
        );
    }
}

#[cfg(test)]
mod hover_tests {
    use super::{HoverAt, Query};
    use crate::load::Arg;
    use crate::{analyze, Analysis};
    use std::path::PathBuf;

    /// A project in a fresh directory of the temporary directory, removed when the test ends.
    struct Project {
        dir: PathBuf,
        analysis: Analysis,
    }

    impl Project {
        fn new(name: &str, files: &[(&str, &str)]) -> Project {
            let dir = std::env::temp_dir().join(format!("kachel-hover-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            for (path, text) in files {
                let file = dir.join(path);
                std::fs::create_dir_all(file.parent().expect("a directory")).expect("a directory");
                std::fs::write(&file, text).expect("a file");
            }
            let args = [Arg { display: dir.display().to_string(), path: dir.clone() }];
            let analysis = analyze(&args).expect("the project loads");
            Project { dir, analysis }
        }

        /// The hover at the `nth` occurrence of `needle` in `file` (0 is the first), at its first character.
        fn hover(&self, file: &str, needle: &str, nth: usize) -> Option<HoverAt> {
            let path = self.dir.join(file);
            let text = std::fs::read_to_string(&path).expect("the file");
            let offset = text.match_indices(needle).nth(nth).expect("the needle occurs").0;
            let query = Query::new(&self.analysis);
            let at = query.locate(&path).expect("the file was checked");
            query.hover(at, offset)
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn show(hover: &HoverAt) -> &str {
        &hover.signature
    }

    #[test]
    fn a_function_shows_its_written_signature_and_its_doc() {
        let p = Project::new(
            "fn",
            &[("main.kl", "--- Doubles a number.\nfn twice(n: int): int\n  n * 2\nend\n\nlet answer = twice(4)\n")],
        );
        let h = p.hover("main.kl", "twice(4)", 0).expect("a hover");
        assert_eq!(show(&h), "fn twice(n: int): int");
        assert_eq!(h.doc.as_deref(), Some("Doubles a number."));
        assert_eq!(h.package, None);
    }

    #[test]
    fn a_function_without_written_types_shows_its_inferred_type() {
        let p = Project::new("fn_inferred", &[("main.kl", "fn inc(n)\n  n + 1\nend\n\nlet next = inc(1)\n")]);
        let h = p.hover("main.kl", "inc(1)", 0).expect("a hover");
        assert_eq!(show(&h), "inc: fn(int) -> int");
    }

    #[test]
    fn a_let_and_a_parameter_show_their_type() {
        let p = Project::new(
            "locals",
            &[(
                "main.kl",
                "let limit = 10\n\nfn clamp(n: int): int\n  let low = 0\n  max(low, n)\nend\n\nlet top = limit\n",
            )],
        );
        assert_eq!(show(&p.hover("main.kl", "limit = 10", 0).expect("a hover")), "limit: int");
        assert_eq!(show(&p.hover("main.kl", "n)", 0).expect("a hover")), "n: int");
        assert_eq!(show(&p.hover("main.kl", "low, n", 0).expect("a hover")), "low: int");
        // The value of `top` is a call, which is not generalised: it has a type all the same.
        let p = Project::new("let_call", &[("main.kl", "fn one(): int\n  1\nend\n\nlet top = one()\n")]);
        assert_eq!(show(&p.hover("main.kl", "top = ", 0).expect("a hover")), "top: int");
    }

    #[test]
    fn an_enum_shows_its_head_and_its_variants() {
        let p = Project::new(
            "enum",
            &[(
                "main.kl",
                "enum Shape\n  Circle(float)\n  Square\nend\n\nlet s: Shape = Square\nlet t: Shape = Shape.Square\n",
            )],
        );
        let h = p.hover("main.kl", "Shape\n", 0).expect("a hover");
        assert!(show(&h).starts_with("enum Shape\n"), "{}", show(&h));
        assert!(show(&h).contains("Circle"), "{}", show(&h));
        assert!(show(&h).contains("Square"), "{}", show(&h));
    }

    #[test]
    fn a_variant_shows_its_enum_and_its_constructor_type() {
        let p = Project::new(
            "variant",
            &[("main.kl", "enum Shape\n  Circle(float)\n  Square\nend\n\nlet s: Shape = Shape.Square\n")],
        );
        let h = p.hover("main.kl", "Square\n", 0).expect("a hover");
        assert_eq!(show(&h), "Shape.Square: Shape");
    }

    #[test]
    fn an_alias_shows_its_declaration() {
        let p = Project::new("alias", &[("main.kl", "type Name = string\n\nlet n: Name = \"x\"\n")]);
        let h = p.hover("main.kl", "Name = \"x\"", 0).expect("a hover");
        assert_eq!(show(&h), "type Name = string");
    }

    #[test]
    fn a_component_shows_its_head_as_written() {
        let p = Project::new(
            "component",
            &[(
                "main.kl",
                "component Badge({label}: {label: string})\n  Text {text = label}\nend\n\n\
                 let b = Badge {label = \"x\"}\n",
            )],
        );
        let h = p.hover("main.kl", "Badge {", 0).expect("a hover");
        assert_eq!(show(&h), "component Badge({label}: {label: string})");
    }

    #[test]
    fn a_prop_of_a_component_element_shows_the_type_of_the_prop() {
        let p = Project::new(
            "component_prop",
            &[(
                "main.kl",
                "component Badge({label}: {label: string})\n  Text {text = label}\nend\n\n\
                 let b = Badge {label = \"x\"}\n",
            )],
        );
        let h = p.hover("main.kl", "label = \"x\"", 0).expect("a hover");
        assert_eq!(show(&h), "label: string");
        // The declared type, also when the value has another one.
        let p = Project::new(
            "component_prop_wrong",
            &[(
                "main.kl",
                "component Badge({label}: {label: string})\n  Text {text = label}\nend\n\nlet b = Badge {label = 1}\n",
            )],
        );
        let h = p.hover("main.kl", "label = 1", 0).expect("a hover");
        assert_eq!(show(&h), "label: string");
    }

    #[test]
    fn a_prop_of_a_built_in_element_shows_the_type_from_its_spec() {
        let p = Project::new("builtin_prop", &[("main.kl", "let t = Text {text = \"a\"}\n")]);
        let h = p.hover("main.kl", "text = ", 0).expect("a hover");
        assert_eq!(show(&h), "text: string");
    }

    #[test]
    fn a_built_in_element_shows_its_name() {
        let p = Project::new("builtin_element", &[("main.kl", "let t = Text {text = \"a\"}\n")]);
        let h = p.hover("main.kl", "Text {", 0).expect("a hover");
        assert_eq!(show(&h), "element Text");
    }

    #[test]
    fn a_built_in_function_shows_its_name_and_type() {
        let p = Project::new("builtin_fn", &[("main.kl", "fn show(): ()\n  print(1)\nend\n")]);
        let h = p.hover("main.kl", "print(1)", 0).expect("a hover");
        assert!(show(&h).starts_with("print"), "{}", show(&h));
        assert_eq!(h.doc, None);
    }

    #[test]
    fn an_intrinsic_of_a_standard_package_shows_its_type_and_its_doc() {
        let p = Project::new("intrinsic", &[("main.kl", "import \"std/str\"\n\nlet t = str.trim(\"  a \")\n")]);
        let h = p.hover("main.kl", "trim(", 0).expect("a hover");
        assert!(show(&h).starts_with("fn trim: "), "{}", show(&h));
        assert!(h.doc.is_some(), "the intrinsic has a doc");
        assert_eq!(h.package.as_deref(), Some("std/str"));
    }

    #[test]
    fn an_import_shows_its_path_and_the_package_doc() {
        let p = Project::new("import", &[("main.kl", "import \"std/str\"\n\nlet t = str.trim(\"  a \")\n")]);
        let h = p.hover("main.kl", "str.trim", 0).expect("a hover");
        assert_eq!(show(&h), "import \"std/str\"");
        assert!(h.doc.is_some(), "std/str has a package doc");
    }

    #[test]
    fn a_function_of_another_package_shows_that_package() {
        let p = Project::new(
            "other_package",
            &[
                ("geo/shapes/shapes.kl", "--- Width times two.\npub fn area(w: int): int\n  w * 2\nend\n"),
                ("main.kl", "import \"geo/shapes\"\n\nlet a = shapes.area(2)\n"),
            ],
        );
        let h = p.hover("main.kl", "area(2)", 0).expect("a hover");
        assert_eq!(show(&h), "fn area(w: int): int");
        assert_eq!(h.doc.as_deref(), Some("Width times two."));
        assert_eq!(h.package.as_deref(), Some("geo/shapes"));
    }

    #[test]
    fn an_expression_after_an_emoji_shows_its_type() {
        let p = Project::new("emoji", &[("main.kl", "let face = \"🙂\"\nlet both = [\"🙂\", face]\n")]);
        let h = p.hover("main.kl", "face]", 0).expect("a hover");
        assert_eq!(show(&h), "face: string");
    }

    #[test]
    fn nothing_at_a_position_without_a_node_gives_no_hover() {
        let p = Project::new("nothing", &[("main.kl", "let a = 1\n")]);
        assert_eq!(p.hover("main.kl", "= 1", 0), None);
    }
}
