//! Semantic analysis: name resolution and Hindley-Milner inference. `analyze` is the one entry point;
//! it returns all diagnostics and, for every file without errors, the file's typed model.

mod check;
mod types;

use kachel_diag::{span_of, Diagnostic, Label, Severity};
use kachel_syntax::ast::{File, NodeId};
use std::ops::Range;

pub use types::Ty;

/// A source file to analyse. Each file is its own package for now.
pub struct Input {
    pub path: String,
    pub text: String,
}

/// What a name refers to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Res {
    /// A parameter or a `let` binding, by the id of its binding node.
    Local(NodeId),
    /// A top-level item of the file, by its index in `File::items`.
    Item(usize),
    Builtin(Builtin),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    /// `forall a. fn(a) -> ()`
    Print,
    /// `forall a. fn(a) -> string`
    Show,
    /// `fn(float) -> int`, truncating toward zero
    Int,
    /// `fn(int) -> float`
    Float,
}

impl Builtin {
    /// The name the built-in is called by.
    pub fn name(self) -> &'static str {
        match self {
            Builtin::Print => "print",
            Builtin::Show => "show",
            Builtin::Int => "int",
            Builtin::Float => "float",
        }
    }
}

/// The result of inference for one file, indexed by `NodeId` (expressions and blocks have a type;
/// `res` is set for names). Entries for nodes that have no type are `Ty::Unit`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    pub types: Vec<Ty>,
    pub res: Vec<Option<Res>>,
    /// The item indices of the top-level lets in the order they are initialised.
    pub init_order: Vec<usize>,
}

/// One analysed file without errors, ready for lowering.
pub struct CheckedFile {
    pub path: String,
    pub text: String,
    pub file: File,
    pub model: Model,
}

pub struct Analysis {
    pub diagnostics: Vec<Diagnostic>,
    pub files: Vec<CheckedFile>,
}

/// Parses, resolves and type-checks every input. A file with syntax errors is not type-checked.
pub fn analyze(inputs: &[Input]) -> Analysis {
    let mut diagnostics = Vec::new();
    let mut files = Vec::new();
    for input in inputs {
        let (file, syntax_errors, node_count) = kachel_syntax::parse(&input.text);
        if !syntax_errors.is_empty() {
            for e in &syntax_errors {
                diagnostics.push(diagnostic(
                    &input.path,
                    &input.text,
                    e.code,
                    e.message.clone(),
                    e.span.clone(),
                    vec![],
                ));
            }
            continue;
        }
        let (diags, model) = check::check_file(&input.path, &input.text, &file, node_count);
        let clean = diags.is_empty();
        diagnostics.extend(diags);
        if clean {
            files.push(CheckedFile {
                path: input.path.clone(),
                text: input.text.clone(),
                file,
                model,
            });
        }
    }
    Analysis { diagnostics, files }
}

/// Builds an error diagnostic from byte ranges in `text`.
pub(crate) fn diagnostic(
    path: &str,
    text: &str,
    code: &'static str,
    message: String,
    span: Range<usize>,
    labels: Vec<(Range<usize>, String)>,
) -> Diagnostic {
    Diagnostic {
        code: code.to_string(),
        severity: Severity::Error,
        message,
        file: path.to_string(),
        span: span_of(text, span),
        labels: labels
            .into_iter()
            .map(|(r, message)| Label {
                span: span_of(text, r),
                message,
            })
            .collect(),
        notes: vec![],
        fixes: vec![],
    }
}
