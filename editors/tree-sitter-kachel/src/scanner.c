// The line rule of ADR 0013: a `(`, a `[` or a `-` that starts a line begins a new statement or arm. This scanner gives the
// call, the index and the subtraction only when no newline lies before the token; otherwise it gives nothing, and the
// generated lexer reads the plain token. A line comment ends at its newline, so a newline after a comment is seen here too.

#include "tree_sitter/parser.h"

enum TokenType { CALL_OPEN, INDEX_OPEN, MINUS, ERROR_SENTINEL };

void *tree_sitter_kachel_external_scanner_create(void) { return NULL; }
void tree_sitter_kachel_external_scanner_destroy(void *payload) { (void)payload; }
unsigned tree_sitter_kachel_external_scanner_serialize(void *payload, char *buffer) {
  (void)payload;
  (void)buffer;
  return 0;
}
void tree_sitter_kachel_external_scanner_deserialize(void *payload, const char *buffer, unsigned length) {
  (void)payload;
  (void)buffer;
  (void)length;
}

bool tree_sitter_kachel_external_scanner_scan(void *payload, TSLexer *lexer, const bool *valid) {
  (void)payload;
  // During error recovery every token is valid; the plain tokens serve then.
  if (valid[ERROR_SENTINEL]) return false;
  while (lexer->lookahead == ' ' || lexer->lookahead == '\t' || lexer->lookahead == '\r') lexer->advance(lexer, true);
  if (lexer->lookahead == '(' && valid[CALL_OPEN]) {
    lexer->advance(lexer, false);
    lexer->result_symbol = CALL_OPEN;
    return true;
  }
  if (lexer->lookahead == '[' && valid[INDEX_OPEN]) {
    lexer->advance(lexer, false);
    lexer->result_symbol = INDEX_OPEN;
    return true;
  }
  if (lexer->lookahead == '-' && valid[MINUS]) {
    lexer->advance(lexer, false);
    // `--` starts a comment and `-=` is an assignment.
    if (lexer->lookahead == '-' || lexer->lookahead == '=') return false;
    lexer->result_symbol = MINUS;
    return true;
  }
  return false;
}
