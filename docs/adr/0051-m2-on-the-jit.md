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

## 70-B: services through the session

Decision
1. **Service operations are shared functions.** The time, process, niri and shell operations and the niri and time
   sources live in `kachel-ir::services` (new). They are written once over the trait `ServiceHost`: the session state,
   the signals of a closure call, and `call_closure`. `Evaluator` (ADR 0049) is a `ServiceHost`. `Machine` and the JIT
   (`CtxHost` over `JitCtx`) implement it, and the interpreter's wrappers only map the results to its panic flow. A
   `Caller` names the program and the function a service runs for, so the error code and span come out the same on both
   backends. Semantics are not copied.
2. **One helper for a service call.** A service call on the JIT is one helper, `kachel_jit_service(ctx, site, args,
   out)`. Its site is a `ServiceSite` in `Tables::services`: the operation (`Native`), the function, the argument types,
   the span and the reader. The helper shares the argument words with `kachel_rt::share_words`, calls the shared
   function and copies the result words. An error becomes a pending panic and the generated code propagates it
   (`propagate_panic`). A niri source read (`global()` of `Native::Niri`) is a service call with no arguments.
3. **Services need a session.** `Compiled::compile_session` compiles the services. `Compiled::compile` (no session)
   refuses a service call at compile time with E0017 ("outside a session"), which is `JitError::Unsupported` and not a
   runtime panic. Which natives are services is decided by `is_service`: `Proc`, `Niri` and `Shell`, and `Time` except
   `time.format`, which is pure (`native_fn`, ADR 0049).
4. **`kachel run --backend=jit` runs the session on the JIT.** The JIT builds the session (`compile_session` over `main`
   and the components) and runs it through the same event loop, fakes and snapshot as the interpreter, with
   `Runtime::with_evaluator`. `shell_refusal` and `run_main_jit` are removed.
5. **`--backend=both` still refuses a shell program.** `both` runs `main` alone and has no event loop; a shell program
   under `both` is refused at compile time with E0017 ("the event loop (a shell program) with `--backend=both`"). This
   is the one deviation from the work order and is lifted with 70-C, which runs both backends through the loop.
6. **Handler panics discard their writes on the JIT.** A click handler runs as a transaction of its writes (ADR 0009,
   ADR 0031): `run_handler` in `kachel-ui` calls `begin_writes`, `commit_writes` or `rollback_writes` on the session, and
   the JIT session uses the same journal. The test `a_click_handler_that_panics_discards_its_writes_on_both_backends`
   runs a writing handler that panics and a writing handler that returns, on both backends, and compares the clicks and
   the scene text.
7. **Fixtures.** `run/backend_jit_unsupported` and `run/backend_both_unsupported` used a construct that the JIT now
   runs (commit 32c8a25 moved their expected column by hand, 4:9 to 4:21). Their program is now the polymorphic recursion
   of `wrap` (ADR 0044), which the JIT still refuses; both print the same E0017 at the recursive call and exit 1.
   `run/shell_jit_refused` passes on the JIT (headless, prints `1`, exit 0, the same output as the interpreter); it is
   covered by `shell/headless_snapshot` and removed. The annotate round trip in `annotate_roundtrip.rs` fails on it,
   which is a separate defect: `annotate` breaks a `component Hello()` file (`expected expression, found ':'`) and is
   not part of this section.

Consequences
- `jit_unsupported.txt` goes from 32 entries to 1: `run/polymorphic_recursion_annotated` (the user decision, ADR 0044).
  The `render/*`, `run/time_*`, `run/proc_*`, `run/niri_*` and `shell/*` cases match on the JIT, and so does
  `run/sample_shell`.
- Tests: the goldens on both backends; `session_tests.rs` has the click test and a leak test
  (`a_click_on_the_jit_gives_back_every_object_it_made_even_when_a_handler_panics`). A mutation check (the handler values
  forgotten in the click helper) made the leak test fail with 2 live objects instead of 0; the mutation was reverted.
  Forgetting the scene tree did not change the count, because the tree holds no counted object.
- Open, not caused by this change: `run` of a program that calls `time.now(1s)` with the real clock and no shell does
  not end. It hangs on the interpreter as on the JIT (both exit 124 under `timeout 10`). It is a pre-existing behaviour
  of the event loop for a real clock, and it is not investigated here.
