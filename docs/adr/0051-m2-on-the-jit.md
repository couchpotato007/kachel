# 0051: The rest of M2 on the JIT (M3-20, #70)

Date: 2026-12-20 · Status: proposed (decided by Claude, for review)

## Context
ADR 0049 put the UI on the JIT. Issue #70 moves the rest of the M2 natives: the regular expressions (`std/re`), JSON
(`std/json`), the services (time, processes, niri, shell) and the headless, inspector and Wayland runs. The work is cut
into parts, each extending this ADR: 70-A (pure natives, this section), 70-B (services through the session), 70-C (both
backends everywhere, inspector, sockets, Wayland, idle). The pattern is the one of ADR 0049: the logic lives in shared
functions that both backends call, and the JIT reaches them through `extern "C"` helpers. Semantics are never copied.

## 70-A: pure natives (no session)

Decision
1. **Regular expressions.** `std/re` runs through the natives of `kachel-rt` (`re_fn`, ADR 0036). A `Regex` value is one
   counted pointer word, as its runtime layout says (`layout.rs`): the JIT classifies `Ty::Regex` as a counted word in
   the same places as a string, and compares it through the type-directed equality helper (`structural`). Nothing else
   about the regex natives changes.
2. **`json.encode`.** The native of `kachel-rt` (`json_fn`, `Encode`) is called like the other natives. `Decode` has no
   native; it is lowered with its type (point 3).
3. **`json.decode` at concrete types.** `ExprKind::JsonDecode` compiles to one helper call, `kachel_jit_json_decode`,
   of a site in `Tables::json`. A site holds the `JsonSchema` of the call and the `DecodeEnums` of the program (new in
   `kachel-ir::json`): the ids and tags of the prelude `Option` and `Result`. The interpreter builds the same
   `DecodeEnums` from the program (`decode` calls `decode_with`), so both backends build the same words; the decoder
   logic is not copied. The helper reads the text, which the code keeps and releases after the call, and returns the
   `Result`, one counted word (an enum with payloads is a variant object). A decode error is an `Err` value, not a panic.
4. **Generic functions are not done.** The work order asked for `json.decode` inside a generic function to decode at
   each instance's type on the JIT, compared with the interpreter. The checker does not allow it: a `json.decode` whose
   expected type still has a type variable is E0323 (ADR 0020, `json_schemas` in `kachel-sema`), and the language has
   no way to pass the type into a generic function yet (ADR 0020, "Consequences"). The instance schemas of ADR 0044
   ("Known gaps") therefore stay open. Accepting such a call needs a language decision (what the constraint on the
   decoded type is, and how the mono pass recomputes the schema from the instance's type). It is not made here; the test
   waits for it.

Consequences
- `run/re_basic`, `run/re_captures`, `run/json_decode_errors` and `run/json_round_trip` leave `jit_unsupported.txt`. The
  LANGUAGE.md blocks of `std/re` and `std/json` run on both backends, and `JIT_SKIPPED` keeps only the polymorphic
  recursion entry (#81).
- Tests: the goldens on both backends; two JIT leak tests in `source_tests.rs` (regex values in a loop, and decoded
  JSON in a loop with the decode-error path), which count the live objects on the program thread. A mutation check
  (the text of `json.decode` is not released) made the JSON leak test fail with 16 live objects; the mutation was
  reverted.
- `DecodeEnums` is public in `kachel-ir`; the `prelude_variant` lookup takes the enum table, not the program.
