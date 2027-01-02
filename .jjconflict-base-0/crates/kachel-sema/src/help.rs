//! The helps of `kachel lsp` while reading and writing (M9): the signature of a call, the inferred types of the named functions
//! that write none, and the color literals.

use crate::cursor::Cursor;
use crate::query::{FileRef, Query, Target};
use kachel_syntax::ast::{ExprKind, FnItem, Item};
use kachel_syntax::{color_rgba, lex, Kind};
use std::ops::Range;

/// The signature of the called function. `parameters` are byte ranges of `label`; `active` is the index of the parameter at the
/// position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureHelp {
    pub label: String,
    pub doc: Option<String>,
    pub parameters: Vec<Range<usize>>,
    pub active: usize,
}

impl Query<'_> {
    /// The signature of the innermost call whose arguments contain `offset`. The value before a `|>` is the first argument.
    /// `None` outside of a call, in the body of a function that is an argument, and after more arguments than there are
    /// parameters.
    pub fn signature_help(&self, at: FileRef, offset: usize) -> Option<SignatureHelp> {
        let cursor = Cursor::inside(self.source(at), offset)?;
        let brackets = cursor.here().iter().rev().take_while(|o| o.is_bracket());
        let calls = brackets.filter_map(|o| cursor.call_at(o.at, cursor.before));
        let (callee, active) = calls.into_iter().find_map(|(end, argument)| {
            let callee = self.find_expr(at, |e| match &e.kind {
                ExprKind::Name(_) if e.span.end == end => Some((e.id, e.span.start)),
                ExprKind::Member { name, .. } if name.span.end == end => Some((e.id, name.span.start)),
                _ => None,
            })?;
            Some((callee, argument))
        })?;
        let (id, start) = callee;
        let function = match self.target_at(at, start) {
            Some(Target::Item(global)) => self.item_by_global(global),
            _ => None,
        };
        let help = if let Some((file, Item::Fn(function))) = function {
            let (label, parameters) = self.written_signature(file, function);
            SignatureHelp { label, doc: self.hover(at, start)?.doc, parameters, active }
        } else {
            // An intrinsic, a variant or a value: its parameters have no names.
            let ty = self.package(at).model.texts.nodes.get(id.0 as usize)?.clone()?;
            let hover = self.hover(at, start)?;
            let name = &self.source(at)[start..].split(|c: char| !c.is_ascii_alphanumeric() && c != '_').next()?;
            let label = format!("{name}: {ty}");
            let parameters = parameters_of(&label, name.len() + 2)?;
            SignatureHelp { label, doc: hover.doc, parameters, active }
        };
        (help.active < help.parameters.len().max(1)).then_some(help)
    }

    /// The signature of a function with the inferred types where the source writes none, and the range of each parameter.
    fn written_signature(&self, file: FileRef, function: &FnItem) -> (String, Vec<Range<usize>>) {
        let text = self.source(file);
        let one_line = |range: Range<usize>| text[range].split_whitespace().collect::<Vec<_>>().join(" ");
        let inferred = |place: usize| {
            let annotations = self.package(file).annotations.iter().filter(|a| a.file == file.file);
            annotations.flat_map(|a| &a.edits).find(|(at, _)| *at == place).map(|(_, text)| text.clone())
        };
        let mut label = format!("fn {}(", function.name.name);
        let mut parameters = Vec::new();
        for (i, param) in function.params.iter().enumerate() {
            if i > 0 {
                label.push_str(", ");
            }
            let start = label.len();
            label.push_str(&param.name.name);
            match &param.ty {
                Some(ty) => label.push_str(&format!(": {}", one_line(ty.span.clone()))),
                None => label.push_str(&inferred(param.name.span.end).unwrap_or_default()),
            }
            parameters.push(start..label.len());
        }
        label.push(')');
        match &function.ret {
            Some(_) => label.push_str(&one_line(function.params_end..function.sig_end)),
            None => label.push_str(&inferred(function.params_end).unwrap_or_default()),
        }
        (label, parameters)
    }

    /// The types that the named functions of a file leave out, as `kachel annotate` would write them: a byte offset and the text
    /// to show there. A type that is not known because of a syntax error is left out.
    pub fn inlay_hints(&self, at: FileRef) -> Vec<(usize, String)> {
        let annotations = self.package(at).annotations.iter().filter(|a| a.file == at.file);
        let mut hints: Vec<_> = annotations.flat_map(|a| a.edits.clone()).filter(|(_, t)| !t.contains('?')).collect();
        hints.sort_by_key(|(offset, _)| *offset);
        hints
    }

    /// The color literals of a file: the byte range and the RGBA bytes of each.
    pub fn colors(&self, at: FileRef) -> Vec<(Range<usize>, [u8; 4])> {
        let text = self.source(at);
        let (tokens, _) = lex(text);
        let colors = tokens.into_iter().filter(|t| t.kind == Kind::Color);
        colors.filter_map(|t| Some((t.span.clone(), color_rgba(&text[t.span])?))).collect()
    }
}

/// The parameters of the function type `fn(A, B) -> R` that starts at the byte `start` of `label`. `None` for another type.
fn parameters_of(label: &str, start: usize) -> Option<Vec<Range<usize>>> {
    let first = start + label[start..].strip_prefix("fn(").map(|_| 3)?;
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut from = first;
    for (i, c) in label[first..].char_indices().map(|(i, c)| (first + i, c)) {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' if depth == 0 => {
                if i > first {
                    out.push(from..i);
                }
                return Some(out);
            }
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                out.push(from..i);
                from = i + 2;
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::SignatureHelp;
    use crate::analyze;
    use crate::load::Arg;
    use crate::query::{FileRef, Query};

    /// Runs `ask` on `text` without its `@`, at the place of the `@`.
    fn with<T>(name: &str, text: &str, ask: impl FnOnce(&Query, FileRef, usize) -> T) -> T {
        let dir = std::env::temp_dir().join(format!("kachel-help-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a directory");
        let offset = text.find('@').unwrap_or(0);
        std::fs::write(dir.join("main.kl"), text.replacen('@', "", 1)).expect("a file");
        let analysis = analyze(&[Arg { display: dir.display().to_string(), path: dir.clone() }]).expect("a project");
        let query = Query::new(&analysis);
        let answer = ask(&query, query.locate(&dir.join("main.kl")).expect("the file"), offset);
        let _ = std::fs::remove_dir_all(&dir);
        answer
    }

    fn help(name: &str, text: &str) -> Option<SignatureHelp> {
        with(name, text, |q, at, offset| q.signature_help(at, offset))
    }

    /// The label with the current parameter in brackets.
    fn marked(name: &str, text: &str) -> String {
        let help = help(name, text).unwrap_or_else(|| panic!("{name}: a signature"));
        let mut label = help.label.clone();
        if let Some(active) = help.parameters.get(help.active) {
            label.insert(active.end, '>');
            label.insert(active.start, '<');
        }
        label
    }

    const ADD: &str =
        "import \"std/math\"\n\n--- Adds.\nfn add(first: int, second: int): int\n  first + second\nend\n\n";

    #[test]
    fn the_parameter_at_the_position_is_the_current_one() {
        let second = "fn add(first: int, <second: int>): int";
        for (i, (call, wanted)) in [
            ("add(@1, 2)", "fn add(<first: int>, second: int): int"),
            ("add(1, 2@)", second),
            // Not finished: no closing bracket, no argument.
            ("add(@", "fn add(<first: int>, second: int): int"),
            ("add(1, @", second),
            // The commas of a nested literal and of a nested call do not count.
            ("add([1, 2].len, @)", second),
            ("add(add(1, 2), @)", second),
            ("add(1, add(@1, 2))", "fn add(<first: int>, second: int): int"),
            // The value before the pipe is the first argument.
            ("1 |> add(@)", second),
            ("1 |> add(@", second),
            ("math.clamp(1.0, @", "clamp"),
        ]
        .iter()
        .enumerate()
        {
            let label = marked(&format!("call{i}"), &format!("{ADD}fn f()\n  let a = {call}\nend\n"));
            assert!(label.contains(wanted), "{call}: {label}");
        }
    }

    #[test]
    fn a_signature_has_the_doc_and_the_inferred_types() {
        assert_eq!(help("doc", &format!("{ADD}let a = add(@)\n")).and_then(|h| h.doc).as_deref(), Some("Adds."));
        let inferred = "fn twice(n)\n  n * 2\nend\n\nlet a = twice(@)\n";
        assert_eq!(marked("inferred", inferred), "fn twice(<n: int>): int");
        assert_eq!(marked("variant", "let a = Some(@)\n").split("->").next(), Some("Some: fn(<a>) "));
        let value = "fn f(go: fn(int, {a: int, b: int}) -> int): int\n  go(1, @)\nend\n";
        assert_eq!(marked("value", value), "go: fn(int, <{a: int, b: int}>) -> int");
        // A text argument, also with a bracket and a comma in it.
        assert_eq!(
            marked("text", "fn say(a: string, b: int)\nend\n\nfn f()\n  say(\"x, (@\", 1)\nend\n"),
            "fn say(<a: string>, b: int): ()"
        );
    }

    #[test]
    fn there_is_no_signature_outside_of_a_call() {
        for (i, rest) in [
            "let a = add(1, 2)@\n",
            "let a = add@(1, 2)\n",
            "let a = add(1, 2, @)\n",
            "let a = (1 + @2)\n",
            "fn g(@a: int)\nend\n",
            "let a = add(1, 2) -- add(@\n",
            "let a = add(fn(): int\n  @\nend, 1)\n",
        ]
        .iter()
        .enumerate()
        {
            assert_eq!(help(&format!("none{i}"), &format!("{ADD}{rest}")), None, "{rest}");
        }
    }

    #[test]
    fn hints_are_at_named_functions_without_annotations_only() {
        let hints = |name: &str, text: &str| -> Vec<(String, String)> {
            with(name, text, |q, at, _| {
                let hints = q.inlay_hints(at).into_iter();
                hints.map(|(offset, hint)| (q.source(at)[..offset].lines().last().unwrap().to_string(), hint)).collect()
            })
        };
        let text = "fn twice(n)\n  let inner = n * 2\n  let f = fn(x) x + 1 end\n  f(inner)\nend\n\n\
                    fn written(n: int): int\n  n\nend\n\nfn half(a: int, b)\n  a + b\nend\n\nlet top = 1\n";
        let wanted = [
            ("fn twice(n", ": int"),
            ("fn twice(n)", ": int"),
            ("fn half(a: int, b", ": int"),
            ("fn half(a: int, b)", ": int"),
        ];
        assert_eq!(hints("hints", text), wanted.map(|(a, b)| (a.to_string(), b.to_string())));
        // The result is not known because of the syntax error; the parameter is.
        assert_eq!(
            hints("broken", "fn f(n)\n  let a: int = n\n  1 +\nend\n"),
            [("fn f(n".to_string(), ": int".to_string())]
        );
    }

    #[test]
    fn colors_are_the_literals_with_their_alpha() {
        let text = "-- #112233\nlet a = [#ff8000, #ff800040]\nlet b = \"#445566\"\n";
        let colors = with("colors", text, |q, at, _| q.colors(at));
        assert_eq!(colors, [(20..27, [255, 128, 0, 255]), (29..38, [255, 128, 0, 64])]);
    }
}
