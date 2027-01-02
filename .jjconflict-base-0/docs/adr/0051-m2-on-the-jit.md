# 0051: The rest of M2 on the JIT (M3-20, #70)

Date: 2026-12-20 · Status: accepted (proposed by Claude, accepted by the user 2026-12-20)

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

## 70-C: both backends everywhere, Wayland, idle

Decision
1. **The integration tests run on both backends.** `inspect.rs`, `event_loop.rs`, `niri_socket.rs`, `niri_fake.rs` and
   `wayland_sway.rs` take the backend as a parameter (`tests/common`, `BACKENDS`), not as copies. `--backend=both` runs
   a shell program through each backend's session and event loop and compares them (E0018, ADR 0040), which lifts the
   refusal of 70-B point 5.
2. **Found by the sway test: a generic component's prop was compiled as `unit`.** A prop without a type annotation is
   generic (SPEC 6.2). `Show({v})` that only interpolates `v` (`"value {v}"`) has a type variable that its use sites
   give. On the JIT its instance was rooted at the empty substitution, so the variable closed to `unit`: the bar showed
   `()` where the output name belongs. Causes: the props record of a component holds the signal of each prop (ADR 0036,
   G6), so the function type shows no prop type (`props_signal_ty` in `kachel-ir::lower`); and the closure of a prop
   is a lambda whose type (`string`) does not show the variable its body reads.
3. **Fix (70-D, decided by Claude).**
   a. A component use is a call. `Prop` records the type of each prop as its body binds it (`Prop::ty`, from the body's
      first `let`). At an element site, mono matches the props the site sets against those types and makes the instance
      (`Mono::component_instance`); the element carries `ElementKind::ComponentInstance { function, instance }`, which
      exists in mono IR only. The session calls the instance (`Evaluator::call_instance`, `Session::call_component`); the
      interpreter keeps calling the component's function.
   b. Components without type variables in their props keep their root instance (the one `kachel render` names). A
      generic component has none: `kachel render` of it on the JIT is refused with E0017, and it is rendered through a
      use site.
   c. The variables of an instance are those of its type and props, plus the body variables that the caller's
      substitution binds (`vars_of`). A body variable that only the body shows (a let-polymorphic local) is not one of
      them, so the instance names of ordinary functions do not move.
   d. The JIT never compiles an open type variable. It refuses the instance with E0017 "an unresolved type in NAME"
      (`declare`), and never closes it to `unit`. Mono closes variables itself, so the test
      `an_instance_with_an_open_type_variable_is_refused_and_never_compiled_as_unit` breaks a mono program on purpose.
   e. Tests: the golden `render/generic_props` (`Show` at `int`, `string` and `bool` in one render) on both backends;
      `kachel dump --stage=mono` shows `Show[int]`, `Show[string]` and `Show[bool]`.
   Not covered: a default of a generic prop is still an entry rooted at the empty substitution, so a default whose type
   is a variable (`x = []` at a variable element type) would compile as `unit`. No program in the repository has one.
4. **Idle (sample bar, headless, real clock, fake niri, release build).** Measured with `mem/idle-70d.sh` (VmRSS after
   5 s, CPU ticks over the next 10 s, 100 ticks per second), three runs per backend:

   | backend | VmRSS (kB)     | CPU over 10 s |
   |---------|----------------|---------------|
   | interp  | 15012 to 15184 | 0.0 %         |
   | JIT     | 18996 to 19192 | 0.0 to 0.1 %  |

   The CPU target holds within one tick. The RSS target is missed: the JIT's idle VmRSS is about 3.9 MB above the
   interpreter's, not investigated here (the compiler and the code of the session are in the process).
5. **The bar's text is right on the JIT.** The sway test's JIT screenshot reads `HEADLESS-1 0 +`, as the interpreter's;
   the `shell/*` goldens, the headless snapshot cases among them, match on both backends.

Consequences
- `run`, `render` and `shell` goldens are unchanged. Two new tests: the unit test on the JIT and the golden
  `render/generic_props`. The sway test runs on both backends in the devshell (1.5 s).
