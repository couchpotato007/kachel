//! Syntax: the lexer, the abstract syntax tree and the recursive-descent parser (SPEC sections 3 and 4).

pub mod ast;
mod lexer;
mod parser;

pub use lexer::{int_value, lex, Kind, Token, KEYWORDS};

use std::ops::Range;

/// A syntax error. `code` is a code of the diagnostic registry; `span` is a byte range in the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxError {
    pub code: &'static str,
    pub message: String,
    pub span: Range<usize>,
}

/// Lexes and parses one file. Returns the tree (only the items that parsed), all syntax errors in
/// source order, and the number of node ids handed out (ids are `0..count`).
pub fn parse(src: &str) -> (ast::File, Vec<SyntaxError>, usize) {
    let (file, errors, next) = parser::parse(src, 0);
    (file, errors, next as usize)
}

/// Like `parse`, but the node ids of the file start at `first_id`, so that the files of one package
/// can share one id space. Returns the next free id.
pub fn parse_from(src: &str, first_id: u32) -> (ast::File, Vec<SyntaxError>, u32) {
    parser::parse(src, first_id)
}

/// Parses a type annotation such as `fn(float) -> float`. Used for the signatures of intrinsics.
pub fn parse_type(src: &str) -> Result<ast::TypeExpr, SyntaxError> {
    parser::parse_type(src)
}
