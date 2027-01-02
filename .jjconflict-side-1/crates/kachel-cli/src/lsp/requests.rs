//! The requests of `kachel lsp` (quick fixes, hover, completion, signature help, inlay hints, colors, definition, references, outline and symbols). A request
//! answers from the analysis that its project kept at the last check; a project that changed is checked first.

use super::project::{self, Key};
use super::{embedded, overlaps, position, uri, Failure, Server, INVALID_PARAMS};
use kachel_diag::Diagnostic;
use kachel_sema::query::{FileRef, HoverAt, Outline, Place, Query};
use kachel_sema::rename::Refusal;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::ops::Range;
use std::path::{Path, PathBuf};

/// `InlayHintKind.Type`.
const TYPE_HINT: u8 = 1;
/// `ErrorCodes.RequestFailed`.
const REQUEST_FAILED: i64 = -32803;
/// `MessageType.Info` of `window/showMessage`.
const INFO: u8 = 3;

impl Server {
    /// `textDocument/codeAction`: one quick fix per fix of a diagnostic that overlaps the range. A project that changed is
    /// checked first.
    pub(super) fn code_action(&mut self, params: &Value) -> Result<Value, Failure> {
        let invalid = || (INVALID_PARAMS, "textDocument.uri and range are needed".to_string());
        let uri = params["textDocument"]["uri"].as_str().ok_or_else(invalid)?;
        let path = uri::path_of_uri(uri).ok_or_else(invalid)?;
        let range = params.get("range").filter(|r| position::bounds(r).is_some()).ok_or_else(invalid)?;
        if let Some(only) = params["context"]["only"].as_array() {
            let wanted = only.iter().any(|kind| kind.as_str().is_some_and(|k| "quickfix".starts_with(k)));
            if !only.is_empty() && !wanted {
                return Ok(json!([]));
            }
        }
        let key = project::key_of(&path, &self.roots, &self.overlay);
        if self.projects.get(&key).is_some_and(|p| p.dirty) {
            self.check(&key);
        }
        let file = path.display().to_string();
        let text = self.text_of(&file);
        let Some(project) = self.projects.get(&key) else { return Ok(json!([])) };
        let wanted = position::bounds(range);
        let mut actions = Vec::new();
        for diagnostic in project.diagnostics.get(&file).into_iter().flatten() {
            let span = position::range(&text, diagnostic.span);
            if !overlaps(wanted, position::bounds(&span)) {
                continue;
            }
            for fix in &diagnostic.fixes {
                let mut changes: Map<String, Value> = Map::new();
                for edit in &fix.edits {
                    let edit_text = self.text_of(&edit.file);
                    let item = json!({"range": position::range(&edit_text, edit.span), "newText": edit.text});
                    let entry = changes
                        .entry(uri::uri_of_path(Path::new(&edit.file)))
                        .or_insert_with(|| Value::Array(Vec::new()));
                    if let Value::Array(items) = entry {
                        items.push(item);
                    }
                }
                actions.push(json!({
                    "title": fix.message,
                    "kind": "quickfix",
                    "diagnostics": [self.lsp_diagnostic(&file, diagnostic)],
                    "edit": {"changes": changes},
                }));
            }
        }
        Ok(Value::Array(actions))
    }

    /// Runs `answer` on the query of the project of the document of `params`, with its file and, if `at_position`, the
    /// byte offset of `params.position`. `None` if the document has no project yet or its file is not in the analysis.
    fn with_query<T>(
        &mut self,
        params: &Value,
        at_position: bool,
        answer: impl FnOnce(&Query, FileRef, usize) -> T,
    ) -> Result<Option<T>, Failure> {
        let invalid = || (INVALID_PARAMS, "textDocument.uri is needed".to_string());
        let uri = params["textDocument"]["uri"].as_str().ok_or_else(invalid)?;
        let path = uri::path_of_uri(uri).ok_or_else(invalid)?;
        let key = project::key_of(&path, &self.roots, &self.overlay);
        if self.projects.get(&key).is_some_and(|p| p.dirty) {
            self.check(&key);
        }
        let Some(analysis) = self.projects.get(&key).and_then(|p| p.analysis.as_ref()) else {
            return Ok(None);
        };
        let query = Query::new(analysis);
        let Some(at) = query.locate(&path).or_else(|| embedded::locate(&query, &path)) else {
            return Ok(None);
        };
        let offset = if at_position {
            let (Some(line), Some(character)) =
                (params["position"]["line"].as_u64(), params["position"]["character"].as_u64())
            else {
                return Err((INVALID_PARAMS, "position.line and position.character are needed".into()));
            };
            position::byte_of_lsp(query.source(at), line, character)
        } else {
            0
        };
        Ok(Some(answer(&query, at, offset)))
    }

    /// `textDocument/hover`: the signature in a `kachel` block, the doc, and the package of the name.
    pub(super) fn hover(&mut self, params: &Value) -> Result<Value, Failure> {
        let found = self.with_query(params, true, |q, at, offset| {
            let hover = q.hover(at, offset)?;
            let contents = json!({"kind": "markdown", "value": hover_markdown(&hover)});
            Some(json!({"contents": contents, "range": position::range(q.source(at), hover.span)}))
        })?;
        Ok(found.flatten().unwrap_or(Value::Null))
    }

    /// `textDocument/completion`: the names of `Query::complete`, in its order (`sortText`), each with its signature and
    /// doc. The editor filters them while the user goes on typing the word.
    pub(super) fn completion(&mut self, params: &Value) -> Result<Value, Failure> {
        let found = self.with_query(params, true, |q, at, offset| {
            let items = q.complete(at, offset).into_iter().enumerate().map(|(i, c)| {
                let mut item = json!({"label": c.name, "kind": completion_kind(c.kind), "sortText": format!("{i:05}")});
                if let Some(signature) = c.signature {
                    item["detail"] = json!(signature);
                }
                if let Some(doc) = c.doc {
                    item["documentation"] = json!({"kind": "markdown", "value": doc});
                }
                item
            });
            items.collect::<Vec<Value>>()
        })?;
        Ok(json!({"isIncomplete": false, "items": found.unwrap_or_default()}))
    }

    /// `textDocument/signatureHelp`: the signature of the call around the position with its current parameter, or null.
    pub(super) fn signature_help(&mut self, params: &Value) -> Result<Value, Failure> {
        let help = self.with_query(params, true, |q, at, offset| q.signature_help(at, offset))?.flatten();
        let Some(help) = help else { return Ok(Value::Null) };
        // A place in the label counts UTF-16 units.
        let units = |byte: usize| help.label[..byte].encode_utf16().count();
        let parameters: Vec<Value> =
            help.parameters.iter().map(|p| json!({"label": [units(p.start), units(p.end)]})).collect();
        let mut signature = json!({"label": help.label, "parameters": parameters});
        if let Some(doc) = help.doc {
            signature["documentation"] = json!({"kind": "markdown", "value": doc});
        }
        Ok(json!({"signatures": [signature], "activeSignature": 0, "activeParameter": help.active}))
    }

    /// `textDocument/inlayHint`: the inferred types of the named functions in the range that write none.
    pub(super) fn inlay_hint(&mut self, params: &Value) -> Result<Value, Failure> {
        let range = position::bounds(&params["range"]).ok_or((INVALID_PARAMS, "range is needed".to_string()))?;
        let hints = self.with_query(params, false, |q, at, _| {
            let hints = q.inlay_hints(at).into_iter().map(|(offset, text)| {
                let place = position::range_bytes(q.source(at), offset..offset)["start"].clone();
                json!({"position": place, "label": text, "kind": TYPE_HINT})
            });
            let place = |hint: &Value| {
                let number = |key: &str| hint["position"][key].as_u64().unwrap_or(0);
                (number("line"), number("character"))
            };
            hints.filter(|hint| range.0 <= place(hint) && place(hint) <= range.1).collect::<Vec<Value>>()
        })?;
        Ok(Value::Array(hints.unwrap_or_default()))
    }

    /// `textDocument/documentColor`: every color literal with its color, each part from 0 to 1.
    pub(super) fn document_color(&mut self, params: &Value) -> Result<Value, Failure> {
        let colors = self.with_query(params, false, |q, at, _| {
            let colors = q.colors(at).into_iter().map(|(span, rgba)| {
                let [red, green, blue, alpha] = rgba.map(|byte| f64::from(byte) / 255.0);
                let color = json!({"red": red, "green": green, "blue": blue, "alpha": alpha});
                json!({"range": position::range_bytes(q.source(at), span), "color": color})
            });
            colors.collect::<Vec<Value>>()
        })?;
        Ok(Value::Array(colors.unwrap_or_default()))
    }

    /// `textDocument/definition`: one `Location`, or null. A name that Kachel implements itself (an intrinsic, a
    /// built-in function or element) has no source: null, and a message says so.
    pub(super) fn definition(&mut self, params: &Value) -> Result<Value, Failure> {
        let mut written = BTreeSet::new();
        let answer = self.with_query(params, true, |q, at, offset| match q.place_at(at, offset) {
            Place::Source { file, span } => Some(match location_of(q, file, span, &mut written) {
                Ok(location) => (location, None),
                Err(reason) => (Value::Null, Some(reason)),
            }),
            Place::Intrinsic(name) => Some((
                Value::Null,
                Some(format!("`{name}` is built into Kachel and has no source; hover shows its documentation")),
            )),
            Place::BuiltIn { name, kind } => Some((
                Value::Null,
                Some(format!("`{name}` is a built-in {kind} and has no source; hover shows its documentation")),
            )),
            Place::Nothing => None,
        })?;
        let Some(Some((location, message))) = answer else {
            return Ok(Value::Null);
        };
        if let Some(message) = message {
            self.show(&message);
        }
        Ok(location)
    }

    /// `textDocument/references`: every occurrence of the symbol, the declaration if `includeDeclaration`. Uses in the
    /// embedded standard files are included; a user's name has none there.
    pub(super) fn references(&mut self, params: &Value) -> Result<Value, Failure> {
        let include = params["context"]["includeDeclaration"].as_bool().unwrap_or(false);
        let mut written = BTreeSet::new();
        let found = self.with_query(params, true, |q, at, offset| {
            let mut spans = q.references_at(at, offset, include).unwrap_or_default();
            spans.sort_by_key(|(file, span)| (q.disk_path(*file).to_path_buf(), span.start));
            let mut locations = Vec::new();
            let mut failure = None;
            for (file, span) in spans {
                match location_of(q, file, span, &mut written) {
                    Ok(location) => locations.push(location),
                    Err(reason) => {
                        failure.get_or_insert(reason);
                    }
                }
            }
            (locations, failure)
        })?;
        let (locations, failure) = found.unwrap_or_default();
        if let Some(reason) = failure {
            self.show(&reason);
        }
        Ok(Value::Array(locations))
    }

    /// `textDocument/prepareRename`: the range of the name at the position, or the reason why it cannot be renamed.
    pub(super) fn prepare_rename(&mut self, params: &Value) -> Result<Value, Failure> {
        let diagnostics = self.project_diagnostics(params)?;
        let found = self.with_query(params, true, |q, at, offset| {
            let span = q.rename_range(at, offset, &diagnostics).map_err(refused)?;
            let name = q.source(at)[span.clone()].to_string();
            Ok(json!({"range": position::range_bytes(q.source(at), span), "placeholder": name}))
        })?;
        found.unwrap_or(Ok(Value::Null))
    }

    /// `textDocument/rename`: the edits of the whole project (#210). A refusal is an error with its code and reason,
    /// which the editor shows.
    pub(super) fn rename(&mut self, params: &Value) -> Result<Value, Failure> {
        let missing = || (INVALID_PARAMS, "newName is needed".to_string());
        let name = params["newName"].as_str().ok_or_else(missing)?;
        let diagnostics = self.project_diagnostics(params)?;
        let key = self.key_of_document(params)?;
        let overlay = self.overlay.clone();
        let found = self.with_query(params, true, |q, at, offset| {
            let recheck = |texts| project::analyse(&key, &crate::overlay_of(overlay, texts));
            let edits = q.rename(at, offset, name, &diagnostics, recheck).map_err(refused)?;
            let mut changes: Map<String, Value> = Map::new();
            for edit in edits {
                let range = position::range_bytes(q.source(edit.file), edit.span);
                let entry = changes.entry(uri::uri_of_path(q.disk_path(edit.file))).or_insert_with(|| json!([]));
                if let Value::Array(items) = entry {
                    items.push(json!({"range": range, "newText": edit.text}));
                }
            }
            Ok(json!({"changes": changes}))
        })?;
        found.unwrap_or(Ok(Value::Null))
    }

    /// `textDocument/formatting`: the edits of `kachel fmt` (ADR 0088) for the text in the editor. Only the white space that
    /// changes is replaced, so the cursor stays. A text with a syntax error is left as it is; its diagnostics say why.
    pub(super) fn formatting(&mut self, params: &Value) -> Result<Value, Failure> {
        let invalid = || (INVALID_PARAMS, "textDocument.uri is needed".to_string());
        let uri = params["textDocument"]["uri"].as_str().ok_or_else(invalid)?;
        let path = uri::path_of_uri(uri).ok_or_else(invalid)?;
        let text = self.text_of(&path.display().to_string());
        let edits = kachel_syntax::format::format_edits(&text).unwrap_or_default();
        let edit =
            |(span, gap): (Range<usize>, String)| json!({"range": position::range_bytes(&text, span), "newText": gap});
        Ok(edits.into_iter().map(edit).collect())
    }

    fn key_of_document(&self, params: &Value) -> Result<Key, Failure> {
        let invalid = || (INVALID_PARAMS, "textDocument.uri is needed".to_string());
        let uri = params["textDocument"]["uri"].as_str().ok_or_else(invalid)?;
        let path = uri::path_of_uri(uri).ok_or_else(invalid)?;
        Ok(project::key_of(&path, &self.roots, &self.overlay))
    }

    /// The diagnostics of the project of the document of `params`, checked again if it changed.
    fn project_diagnostics(&mut self, params: &Value) -> Result<Vec<Diagnostic>, Failure> {
        let key = self.key_of_document(params)?;
        if self.projects.get(&key).is_some_and(|p| p.dirty) {
            self.check(&key);
        }
        let project = self.projects.get(&key);
        Ok(project.map(|p| p.diagnostics.values().flatten().cloned().collect()).unwrap_or_default())
    }

    /// `textDocument/documentSymbol`: the outline of the file, hierarchical.
    pub(super) fn document_symbol(&mut self, params: &Value) -> Result<Value, Failure> {
        let found = self.with_query(params, false, |q, at, _| {
            let text = q.source(at);
            q.outline(at).iter().map(|o| document_symbol_of(text, o)).collect::<Vec<Value>>()
        })?;
        Ok(Value::Array(found.unwrap_or_default()))
    }

    /// `workspace/symbol`: the items, tests and variants of every project whose name contains the letters of `query` in
    /// order (ignoring case). The embedded standard files are left out.
    pub(super) fn workspace_symbol(&mut self, params: &Value) -> Result<Value, Failure> {
        let wanted = params["query"].as_str().unwrap_or("").to_string();
        let dirty: Vec<Key> = self.projects.values().filter(|p| p.dirty).map(|p| p.key.clone()).collect();
        for key in dirty {
            self.check(&key);
        }
        let mut seen: BTreeSet<(PathBuf, usize)> = BTreeSet::new();
        let mut out = Vec::new();
        for project in self.projects.values().filter(|p| !matches!(p.key, Key::Embedded(_))) {
            let Some(analysis) = project.analysis.as_ref() else {
                continue;
            };
            let query = Query::new(analysis);
            for at in query.files() {
                if query.embedded(at) {
                    continue;
                }
                let (text, path) = (query.source(at), query.disk_path(at));
                for item in query.outline(at) {
                    let mut entries = vec![(item.name.clone(), item.kind, None, item.span.clone())];
                    for child in &item.children {
                        entries.push((child.name.clone(), child.kind, Some(item.name.clone()), child.span.clone()));
                    }
                    for (name, kind, container, span) in entries {
                        if !subsequence(&wanted, &name) || !seen.insert((path.to_path_buf(), span.start)) {
                            continue;
                        }
                        let location =
                            json!({"uri": uri::uri_of_path(path), "range": position::range_bytes(text, span)});
                        let mut symbol = json!({"name": name, "kind": lsp_kind(kind), "location": location});
                        if let Some(container) = container {
                            symbol["containerName"] = json!(container);
                        }
                        out.push(symbol);
                    }
                }
            }
        }
        Ok(Value::Array(out))
    }

    /// Sends `window/showMessage` (information).
    fn show(&self, message: &str) {
        self.send(
            &json!({"jsonrpc": "2.0", "method": "window/showMessage", "params": {"type": INFO, "message": message}}),
        );
    }
}

/// The `Location` of a span of an analysed file. An embedded standard file is written to the cache directory first,
/// once per request (`written` holds the packages that are there); the error is the message of the server.
fn location_of(q: &Query, file: FileRef, span: Range<usize>, written: &mut BTreeSet<usize>) -> Result<Value, String> {
    if !q.embedded(file) {
        let range = position::range_bytes(q.source(file), span);
        return Ok(json!({"uri": uri::uri_of_path(q.disk_path(file)), "range": range}));
    }
    if !written.contains(&file.package) {
        embedded::write_package(q, file)
            .map_err(|reason| format!("the standard package cannot be opened: {reason}"))?;
        written.insert(file.package);
    }
    let path = embedded::root().unwrap_or_default().join(q.path(file));
    Ok(json!({"uri": uri::uri_of_path(&path), "range": position::range_bytes(q.source(file), span)}))
}

/// The error of a refused rename (LSP `RequestFailed`).
fn refused(refusal: Refusal) -> Failure {
    (REQUEST_FAILED, format!("{}: {}", refusal.code, refusal.message))
}

/// `textDocument/colorPresentation`: the literal of a color that the user picked, without an alpha of 1.
pub(super) fn color_presentation(params: &Value) -> Result<Value, Failure> {
    let part = |key: &str| params["color"][key].as_f64().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    let (Some(red), Some(green), Some(blue), Some(alpha)) = (part("red"), part("green"), part("blue"), part("alpha"))
    else {
        return Err((INVALID_PARAMS, "color with red, green, blue and alpha is needed".into()));
    };
    let mut label = format!("#{red:02x}{green:02x}{blue:02x}");
    if alpha != 0xff {
        label.push_str(&format!("{alpha:02x}"));
    }
    Ok(json!([{"label": label}]))
}

/// The markdown of a hover: the signature in a `kachel` block, the doc, and the package in italics.
fn hover_markdown(hover: &HoverAt) -> String {
    let mut text = format!("```kachel\n{}\n```", hover.signature);
    if let Some(doc) = &hover.doc {
        text.push_str("\n\n");
        text.push_str(doc);
    }
    if let Some(package) = &hover.package {
        text.push_str(&format!("\n\n*{package}*"));
    }
    text
}

/// A `DocumentSymbol` of the outline, with its children.
fn document_symbol_of(text: &str, outline: &Outline) -> Value {
    let children: Vec<Value> = outline.children.iter().map(|c| document_symbol_of(text, c)).collect();
    json!({
        "name": outline.name,
        "kind": lsp_kind(outline.kind),
        "range": position::range_bytes(text, outline.span.clone()),
        "selectionRange": position::range_bytes(text, outline.name_span.clone()),
        "children": children,
    })
}

/// The LSP `SymbolKind` of one of the kinds of `Outline`.
fn lsp_kind(kind: &str) -> u8 {
    match kind {
        "fn" => 12,
        "component" => 5,
        "enum" => 10,
        "variant" => 22,
        "type" => 23,
        "test" => 6,
        // `let`, `state` and `derived`, and nothing else: a variable.
        _ => 13,
    }
}

/// The LSP `CompletionItemKind` of one of the kinds of `Completion`.
fn completion_kind(kind: &str) -> u8 {
    match kind {
        "fn" | "function" => 3,
        "component" | "element" => 7,
        "field" => 5,
        "package" => 9,
        "prop" => 10,
        "enum" => 13,
        "keyword" => 14,
        "variant" => 20,
        "type" => 22,
        // `local`, `param`, `let`, `state` and `derived`: a variable.
        _ => 6,
    }
}

/// Whether the letters of `wanted` occur in `name` in this order, ignoring case.
fn subsequence(wanted: &str, name: &str) -> bool {
    let name = name.to_lowercase();
    let mut rest = name.chars();
    wanted.to_lowercase().chars().all(|letter| rest.any(|c| c == letter))
}
