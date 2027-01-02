//! Rename (ADR 0086, #210): the edits that give a name another one in the whole project. A rename that could change the
//! program is refused. To know that, the edited texts are analysed again: they must have no error, and every name must
//! still mean what it meant before.

use crate::query::{FileRef, Place, Query, Target};
use crate::Analysis;
use kachel_diag::{span_of, Diagnostic, Severity};
use kachel_std::PRELUDE_PATH;
use kachel_syntax::ast::{FnItem, Item, TypeKind, Visibility};
use kachel_syntax::{lex, Kind};
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::PathBuf;

/// Why a name is not renamed: the diagnostic code and the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
}

/// One edit of a rename: `text` replaces the bytes `span` of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenameEdit {
    pub file: FileRef,
    pub span: Range<usize>,
    pub text: String,
    /// Where the value starts in `text`, if a shorthand `{text}` became `{text = label}`.
    value_at: usize,
}

/// A name in the source and what it means, in a form that is the same before and after a rename: the file, the byte
/// offset, and the meaning.
type Use = (usize, usize, usize, String);

fn refuse<T>(code: &'static str, message: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal { code, message: message.into() })
}

/// The first error of a project.
fn has_error(diagnostics: &[Diagnostic]) -> Option<&Diagnostic> {
    diagnostics.iter().find(|d| d.severity == Severity::Error)
}

fn place_text(d: &Diagnostic) -> String {
    format!("{}:{}: {}: {}", d.file, d.span.start.line, d.code, d.message)
}

impl Query<'_> {
    /// The span of the name at `offset`, if it can be renamed. `diagnostics` are those of the project.
    pub fn rename_range(
        &self,
        at: FileRef,
        offset: usize,
        diagnostics: &[Diagnostic],
    ) -> Result<Range<usize>, Refusal> {
        self.renamed(at, offset, diagnostics).map(|(_, span)| span)
    }

    /// `rename`: the edits that rename the name at `offset` to `name`, by file and position. `recheck` analyses the project with
    /// the given texts in place of the files at the paths, and gives its analysis and diagnostics.
    pub fn rename(
        &self,
        at: FileRef,
        offset: usize,
        name: &str,
        diagnostics: &[Diagnostic],
        recheck: impl FnOnce(Vec<(PathBuf, String)>) -> Result<(Analysis, Vec<Diagnostic>), String>,
    ) -> Result<Vec<RenameEdit>, Refusal> {
        let (target, span) = self.renamed(at, offset, diagnostics)?;
        let old = &self.source(at)[span];
        let (tokens, errors) = lex(name);
        let whole = tokens.first().is_some_and(|t| matches!(t.kind, Kind::Ident) && t.span == (0..name.len()));
        if !whole || !errors.is_empty() || name == "_" {
            return refuse(
                "E0039",
                format!("`{name}` is not a valid name: a name has letters, digits and `_`, and is not a keyword"),
            );
        }
        if name == old {
            return Ok(Vec::new());
        }
        let edits = self.edits(&target, name)?;
        let mut texts: BTreeMap<PathBuf, String> = BTreeMap::new();
        // From the last edit to the first, so that the offsets stay right.
        for edit in edits.iter().rev() {
            let text = texts
                .entry(self.disk_path(edit.file).to_path_buf())
                .or_insert_with(|| self.source(edit.file).to_string());
            text.replace_range(edit.span.clone(), &edit.text);
        }
        let clash = |reason: String| refuse("E0040", format!("cannot rename `{old}` to `{name}`: {reason}"));
        let (analysis, diagnostics) = match recheck(texts.into_iter().collect()) {
            Ok(result) => result,
            Err(reason) => return clash(format!("the result cannot be checked: {reason}")),
        };
        if let Some(d) = has_error(&diagnostics) {
            return clash(format!("the result would have an error, {}", place_text(d)));
        }
        let after = Query::new(&analysis);
        if let Some(place) = self.changed_meaning(&edits, &after) {
            return refuse(
                "E0041",
                format!("cannot rename `{old}` to `{name}`: a name at {place} would mean something else"),
            );
        }
        Ok(edits)
    }

    /// The symbol at `offset` and the span of its name there, or why it cannot be renamed.
    fn renamed(
        &self,
        at: FileRef,
        offset: usize,
        diagnostics: &[Diagnostic],
    ) -> Result<(Target, Range<usize>), Refusal> {
        if let Some(d) = has_error(diagnostics) {
            return refuse("E0037", format!("cannot rename in a project with errors, such as {}", place_text(d)));
        }
        let Some((target, span)) = self.occurrence_at(at, offset).or_else(|| self.alias_at(at, offset)) else {
            return refuse("E0038", self.no_target(at, offset));
        };
        let name = &self.source(at)[span.clone()];
        let file = match self.target_place(&target) {
            Place::Source { file, .. } if !self.embedded(file) => file,
            Place::Source { file, .. } => {
                let package = &self.analysis.packages[file.package].name;
                let origin = if package == PRELUDE_PATH {
                    "is part of the language".to_string()
                } else {
                    format!("belongs to the standard package `{package}`")
                };
                return refuse("E0038", format!("cannot rename `{name}`: it {origin}"));
            }
            _ => return refuse("E0038", format!("cannot rename `{name}`: it belongs to a standard package")),
        };
        if let Target::Item(global) = &target {
            if let Some((_, Item::Fn(f))) = self.item_by_global(*global) {
                let root = self.analysis.packages[file.package].name.is_empty();
                if root && f.vis == Visibility::Pub && f.name.name == "main" && f.params.is_empty() {
                    return refuse("E0038", "cannot rename `main`: `kachel run` starts the program by this name");
                }
            }
        }
        if let Some(component) = self.component_of_prop(&target) {
            if props_type(component).is_none() && component.params.first().is_some_and(|p| p.ty.is_some()) {
                let text = format!(
                    "cannot rename the prop `{name}`: the props of `{}` have a named type, and its fields are record fields",
                    component.name.name
                );
                return refuse("E0038", text);
            }
        }
        Ok((target, span))
    }

    /// Why there is no symbol at `offset`.
    fn no_target(&self, at: FileRef, offset: usize) -> String {
        if let Place::BuiltIn { name, .. } = self.place_at(at, offset) {
            return format!("cannot rename `{name}`: it is part of the language");
        }
        let text = self.source(at);
        let (tokens, _) = lex(text);
        let found = tokens.iter().position(|t| t.span.contains(&offset) && matches!(t.kind, Kind::Ident));
        let Some(k) = found else {
            return "there is no name to rename here".into();
        };
        let name = &text[tokens[k].span.clone()];
        if self.built_in_prop(at, offset) {
            return format!("cannot rename `{name}`: it is a property of a built-in element");
        }
        let is = |k: Option<usize>, wanted: &[&str]| {
            k.and_then(|k| tokens.get(k)).is_some_and(|t| matches!(t.kind, Kind::Punct(p) if wanted.contains(&p)))
        };
        if is(k.checked_sub(1), &["."]) || is(Some(k + 1), &["=", ":"]) {
            return format!(
                "cannot rename the record field `{name}`: a record type has no single definition, so its uses are not known"
            );
        }
        format!("cannot rename `{name}`: it has no definition in the project")
    }

    /// The import whose alias is at `offset`.
    fn alias_at(&self, at: FileRef, offset: usize) -> Option<(Target, Range<usize>)> {
        let imports = &self.analysis.packages[at.package].files[at.file].file.imports;
        imports.iter().enumerate().find_map(|(decl, import)| {
            let span = import.alias.as_ref()?.span.clone();
            let target = Target::Import { package: at.package, file: at.file, decl };
            span.contains(&offset).then_some((target, span))
        })
    }

    /// The component that `target` is a prop of.
    fn component_of_prop(&self, target: &Target) -> Option<&FnItem> {
        let Target::Local { .. } = target else { return None };
        let Place::Source { file, span } = self.target_place(target) else { return None };
        self.analysis.packages[file.package].files[file.file].file.items.iter().find_map(|item| match item {
            Item::Fn(f) => {
                let props = &f.component.as_ref()?.props;
                props.iter().any(|p| p.name.span == span).then_some(f)
            }
            _ => None,
        })
    }

    /// The edits that rename every occurrence of `target`, sorted by file and position.
    fn edits(&self, target: &Target, name: &str) -> Result<Vec<RenameEdit>, Refusal> {
        let mut edits: Vec<RenameEdit> = Vec::new();
        let plain = |file: FileRef, span: Range<usize>| RenameEdit { file, span, text: name.to_string(), value_at: 0 };
        for (file, span) in self.occurrences_of(target) {
            let old = &self.source(file)[span.clone()];
            let (label, value) = self.shorthand_at(file, &span, target);
            edits.push(match (label, value) {
                (true, false) => {
                    let text = format!("{name} = {old}");
                    RenameEdit { file, span, text, value_at: name.len() + 3 }
                }
                (false, true) => {
                    let text = format!("{old} = {name}");
                    RenameEdit { file, span, text, value_at: old.len() + 3 }
                }
                _ => plain(file, span),
            });
        }
        if let Target::Import { package, file, decl } = target {
            let import = &self.analysis.packages[*package].files[*file].file.imports[*decl];
            let file = FileRef { package: *package, file: *file };
            edits.push(match &import.alias {
                Some(alias) => plain(file, alias.span.clone()),
                None => {
                    let end = import.path_span.end;
                    RenameEdit { file, span: end..end, text: format!(" as {name}"), value_at: 0 }
                }
            });
        }
        // A prop is a field of the props type in the head too.
        if let (Some(component), Place::Source { file, span }) =
            (self.component_of_prop(target), self.target_place(target))
        {
            let old = &self.source(file)[span];
            let fields = props_type(component).into_iter().flatten();
            edits.extend(fields.filter(|(field, _)| field == old).map(|(_, span)| plain(file, span)));
        }
        if edits.iter().any(|e| self.embedded(e.file)) {
            return refuse("E0038", "the name is used in a standard package");
        }
        edits.sort_by_key(|e| (e.file.package, e.file.file, e.span.start));
        edits.dedup();
        Ok(edits)
    }

    /// The place of the first name that means something else in `after`, the project with the edits.
    fn changed_meaning(&self, edits: &[RenameEdit], after: &Query) -> Option<String> {
        let moved = |file: FileRef, start: usize, label: bool| {
            let mut to = start as isize;
            for e in edits.iter().filter(|e| e.file == file) {
                if e.span.end <= start {
                    to += e.text.len() as isize - e.span.len() as isize;
                } else if e.span.start == start && !label {
                    to += e.value_at as isize;
                }
            }
            to as usize
        };
        let before: BTreeMap<Use, usize> = self.uses(&moved);
        let now: BTreeMap<Use, usize> = after.uses(&|_, start, _| start);
        let lost = before.iter().find(|(key, _)| !now.contains_key(*key)).map(|(key, start)| (self, key, *start));
        let new = || now.iter().find(|(key, _)| !before.contains_key(*key)).map(|(key, start)| (after, key, *start));
        let (query, (package, file, ..), start) = lost.or_else(new)?;
        let file = FileRef { package: *package, file: *file };
        // A rename adds no lines, so a line is the same before and after it.
        let line = span_of(query.source(file), start..start).start.line;
        Some(format!("{}:{line}", self.path(file)))
    }

    /// Every name of the project with its meaning, at the offset that `moved` gives for it, and the offset where it is.
    fn uses(&self, moved: &dyn Fn(FileRef, usize, bool) -> usize) -> BTreeMap<Use, usize> {
        let mut out = BTreeMap::new();
        for (file, start, label, target) in self.all_occurrences() {
            // A local name has no number that stays the same, but the place of its declaration.
            let meaning = match self.target_place(target) {
                Place::Source { file, span } if matches!(target, Target::Local { .. }) => {
                    format!("local {}/{}/{}", file.package, file.file, moved(file, span.start, false))
                }
                _ => format!("{target:?}"),
            };
            out.insert((file.package, file.file, moved(file, start, label), meaning), start);
        }
        for (file, start, meaning) in self.unnamed_uses() {
            out.insert((file.package, file.file, moved(file, start, false), meaning), start);
        }
        out
    }
}

/// The names of the fields of a component's props type, if the head writes the record type itself.
fn props_type(component: &FnItem) -> Option<Vec<(String, Range<usize>)>> {
    match &component.params.first()?.ty.as_ref()?.kind {
        TypeKind::Record { fields, .. } => {
            Some(fields.iter().map(|f| (f.name.name.clone(), f.name.span.clone())).collect())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::load::Arg;
    use crate::query::Query;
    use crate::{analyze, analyze_overlay, Overlay, Policy};
    use std::path::Path;

    /// The files with their names, separated by `== name` lines, after the name at `@` is renamed to `name`; or the
    /// refusal. The result is checked again: no errors, and the old name back gives the old texts.
    fn renamed(case: &str, files: &str, name: &str) -> Result<String, String> {
        // Tests of one process may name the same case: each call has a directory of its own.
        static CALL: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let call = CALL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("kachel-rename-{}-{call}-{case}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut marker = None;
        let mut written: Vec<(String, String)> = Vec::new();
        for part in files.split("== ").filter(|p| !p.is_empty()) {
            let (file, text) = part.split_once('\n').expect("a file name");
            if let Some(offset) = text.find('@') {
                marker = Some((dir.join(file), offset));
            }
            let text = text.replacen('@', "", 1);
            std::fs::create_dir_all(dir.join(file).parent().expect("a parent")).expect("a directory");
            std::fs::write(dir.join(file), &text).expect("a file");
            written.push((file.to_string(), text));
        }
        let (path, offset) = marker.expect("a marker");
        let args = [Arg { display: String::new(), path: dir.clone() }];
        let result = rename_at(&args, &path, offset, name);
        let unchanged = |file: &str, text: &str| std::fs::read_to_string(dir.join(file)).expect("a file") == text;
        assert!(written.iter().all(|(file, text)| unchanged(file, text)), "a rename writes no file");
        let result = result.map(|texts| {
            for (file, text) in &mut written {
                if let Some((_, new)) = texts.iter().find(|(p, _)| p.ends_with(&*file)) {
                    *text = new.clone();
                    std::fs::write(dir.join(&*file), new).expect("a file");
                }
            }
            let again = analyze(&args).expect("a project");
            assert!(again.diagnostics.iter().all(|d| !d.code.starts_with('E')), "{case}: {:?}", again.diagnostics);
            written.iter().map(|(file, text)| format!("== {file}\n{text}")).collect()
        });
        let _ = std::fs::remove_dir_all(&dir);
        result
    }

    fn rename_at(
        args: &[Arg],
        path: &Path,
        offset: usize,
        name: &str,
    ) -> Result<Vec<(std::path::PathBuf, String)>, String> {
        let analysis = analyze(args).expect("a project");
        let query = Query::new(&analysis);
        let at = query.locate(path).expect("the file");
        let mut result = Vec::new();
        let edits = query.rename(at, offset, name, &analysis.diagnostics, |texts| {
            result = texts.clone();
            let mut overlay = Overlay::default();
            texts.iter().for_each(|(path, text)| overlay.insert(path, text.clone()));
            let mut after = analyze_overlay(args, Policy::Machine, &overlay).map_err(|e| e.to_string())?;
            let diagnostics = std::mem::take(&mut after.diagnostics);
            Ok((after, diagnostics))
        });
        edits.map(|_| result).map_err(|r| format!("{}: {}", r.code, r.message))
    }

    /// Checks a rename of one file against the text it must give.
    fn gives(case: &str, text: &str, name: &str, wanted: &str) {
        let result = renamed(case, &format!("== main.kl\n{text}"), name);
        assert_eq!(result, Ok(format!("== main.kl\n{wanted}")), "{case}");
    }

    fn refused(case: &str, text: &str, name: &str, code: &str, part: &str) {
        let result = renamed(case, &format!("== main.kl\n{text}"), name);
        let message = result.expect_err(case);
        assert!(message.starts_with(code) && message.contains(part), "{case}: {message}");
    }

    const SHAPES: &str = "== geo/shapes.kl
pub enum Shape
  Dot
  Box(int)
end

pub type Sizes = [int]

pub let unit = 1

pub fn area(shape: Shape): int
  match shape
    Dot => unit
    Box(side) => side * side
  end
end
== main.kl
import \"geo\"

let sizes: geo.Sizes = [geo.unit]

pub fn main()
  let shape = geo.Box(2)
  print(\"{geo.area(shape)} and {sizes[0]}\")
end
";

    #[test]
    fn a_name_is_renamed_in_every_package_and_in_interpolations() {
        for (from, name, uses) in [
            ("area", "surface", 2),
            ("Sizes", "Lengths", 2),
            ("unit", "one", 3),
            ("Box", "Square", 3),
            ("Shape", "Form", 2),
        ] {
            let old = SHAPES.split("\n\n").collect::<Vec<_>>().join("\n\n");
            let mark = [format!("fn {from}"), format!("type {from}"), format!("let {from}"), format!("enum {from}")];
            let start = mark.iter().find_map(|m| Some(old.find(m.as_str())? + m.len() - from.len()));
            let start = start.unwrap_or_else(|| old.find(&format!("  {from}(")).expect(from) + 2);
            let marked = format!("{}@{}", &old[..start], &old[start..]);
            let new = renamed(from, &marked, name).unwrap_or_else(|e| panic!("{from}: {e}"));
            assert_eq!(new.matches(name).count(), uses, "{from}: {new}");
            let word = |text: &str| text.split(|c: char| !c.is_alphanumeric()).filter(|w| *w == from).count();
            assert_eq!(word(&new), 0, "{from}: {new}");
        }
    }

    #[test]
    fn an_import_gets_an_alias_or_a_new_one() {
        let new = renamed("import", &SHAPES.replacen("= geo.Box", "= g@eo.Box", 1), "shapes").expect("a rename");
        assert!(new.contains("import \"geo\" as shapes\n"), "{new}");
        assert!(new.contains("{shapes.area(shape)} and"), "{new}");
        assert_eq!(new.matches("geo").count(), 2, "the directory and the path stay: {new}");
        let alias = "import \"std/math\" as m@\n\nlet a = m.abs(-1)\n".replace("m@", "@m");
        gives("alias", &alias, "calc", "import \"std/math\" as calc\n\nlet a = calc.abs(-1)\n");
    }

    #[test]
    fn a_shorthand_keeps_its_meaning() {
        gives(
            "record",
            "fn f(te@xt: string, size: int)\n  let r = {text, size}\n  let s = {r with text}\n  print(\"{s.text}{text}\")\nend\n",
            "label",
            "fn f(label: string, size: int)\n  let r = {text = label, size}\n  let s = {r with text = label}\n  print(\"{s.text}{label}\")\nend\n",
        );
        gives(
            "pattern",
            "fn f(r: {a: int, b: int}): int\n  let {a, b} = r\n  @a + b\nend\n",
            "first",
            "fn f(r: {a: int, b: int}): int\n  let {a = first, b} = r\n  first + b\nend\n",
        );
        gives(
            "element",
            "component Label({name}: {name: string})\n  let t@ext = name\n  Text { text }\nend\n",
            "shown",
            "component Label({name}: {name: string})\n  let shown = name\n  Text { text = shown }\nend\n",
        );
    }

    #[test]
    fn a_prop_is_renamed_in_the_head_the_component_and_the_calls() {
        let text = "component Card({t@itle, wide = false}: {title: string, wide: bool})
  let r = {title}
  Text { text = \"{title}{r.title}\" }
end

component Page({title}: {title: string})
  Row {
    Card { title },
    Card { title = \"a\", wide = true }
  }
end
";
        let wanted = "component Card({heading, wide = false}: {heading: string, wide: bool})
  let r = {title = heading}
  Text { text = \"{heading}{r.title}\" }
end

component Page({title}: {title: string})
  Row {
    Card { heading = title },
    Card { heading = \"a\", wide = true }
  }
end
";
        gives("prop", text, "heading", wanted);
        let untyped = "component A({@size})\n  Box { width = size }\nend\n\ncomponent B()\n  A { size = 1px }\nend\n";
        let sided = "component A({side})\n  Box { width = side }\nend\n\ncomponent B()\n  A { side = 1px }\nend\n";
        gives("prop_untyped", untyped, "side", sided);
        // From a call, and back.
        let back = wanted.replace("Card { heading = \"a\"", "Card { @heading = \"a\"");
        let result = renamed("prop_back", &format!("== main.kl\n{back}"), "title").expect("a rename");
        assert!(
            result.contains("Card { title = title }") && result.contains("({title, wide = false}: {title:"),
            "{result}"
        );
        // A component that hands its prop on to itself: the label and the value are the same name.
        gives(
            "recursion",
            "component Tree({dep@th}: {depth: int})\n  Row { if depth > 0 then Tree { depth } end }\nend\n",
            "level",
            "component Tree({level}: {level: int})\n  Row { if level > 0 then Tree { level } end }\nend\n",
        );
    }

    #[test]
    fn what_has_no_definition_in_the_project_is_refused() {
        let field = "fn f(r: {a: int}): int\n  r.@a\nend\n";
        refused("field", field, "b", "E0038", "record field `a`");
        refused("label", "let r = {@a = 1}\n", "b", "E0038", "record field `a`");
        refused("std", "import \"std/math\"\n\nlet a = math.@abs(1)\n", "b", "E0038", "standard package");
        refused("prelude", "let a = @Some(1)\n", "Any", "E0038", "part of the language");
        refused("builtin", "fn f()\n  @print(\"\")\nend\n", "b", "E0038", "part of the language");
        refused("element", "component A()\n  @Row {}\nend\n", "B", "E0038", "part of the language");
        refused("prop", "component A()\n  Text { @text = \"\" }\nend\n", "b", "E0038", "built-in element");
        refused("nothing", "let a = @1\n", "b", "E0038", "no name");
        refused("main", "pub fn @main()\nend\n", "start", "E0038", "kachel run");
        let alias = "type P = {a: int}\n\ncomponent A({@a}: P)\n  Text { text = \"{a}\" }\nend\n";
        refused("props_type", alias, "b", "E0038", "named type");
    }

    #[test]
    fn errors_and_invalid_names_are_refused() {
        refused("errors", "let @a = 1\nlet b: string = 1\n", "c", "E0037", "main.kl:2");
        for (i, name) in ["", "1a", "a b", "end", "_", "a-b", "ü", "a "].iter().enumerate() {
            refused(&format!("name{i}"), "let @a = 1\n", name, "E0039", "not a valid name");
        }
        gives("same", "let @a = 1\n", "a", "let a = 1\n");
    }

    #[test]
    fn a_clash_and_a_changed_meaning_are_refused() {
        refused("clash", "let @a = 1\nlet b = 2\n", "b", "E0040", "E0202");
        // The use of the item is inside the scope of a parameter with the new name.
        refused("shadowed", "let @a = 1\n\nfn f(b: int): int\n  a + b\nend\n", "b", "E0041", "main.kl:4");
        // The new name takes the uses of another one.
        refused("shadows", "let b = 1\n\nfn f(@a: int): int\n  a + b\nend\n", "b", "E0041", "main.kl:4");
        let print = "fn f(@a: fn(string) -> ())\n  a(\"\")\n  print(\"\")\nend\n";
        refused("builtin_shadow", print, "print", "E0041", "main.kl:3");
        // A child that would become a prop.
        let child = "component A({@inner}: {inner: Element})\n  Row { inner }\nend\n";
        gives("child", child, "content", &child.replace("@inner", "content").replace("inner", "content"));
    }
}
