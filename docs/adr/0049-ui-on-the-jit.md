# 0049: The UI on the JIT (M3-19, #69)

Date: 2026-12-20 · Status: accepted (proposed by Claude, accepted by the user 2026-12-20)

## Context
ADRs 0043–0048 brought the language to the JIT, and ADR 0036 defined the signal and UI values (signal handles are
`Ty::Signal` words, elements and regions are opaque objects). Until M3-19 the UI (`kachel-ui`), the inspector and the
event loop ran only on the interpreter: `kachel_ir::Session` wrapped the interpreter's `Machine`, and the signal graph
called back into it through `Host`. Issue #69 puts components, state, bindings and `kachel render` on the JIT, and makes
`--backend=both` cover `render` (ADR 0040).

## Decision
1. **Evaluator split.** `kachel_ir::Evaluator` is the trait of what a session needs from program code: its state, the
   top-level lets, a call of a function instance, a call of a closure object, and `function_of` (the program function of a
   function value). `Machine` implements it without a change in behaviour. `JitEvaluator` in `kachel-jit` implements it
   over the compiled program. `Session` holds a `Box<dyn Evaluator>` next to the signal store, the scheduler and the
   sources (`SessionState`). `Runtime::with_evaluator(program, clock, fake_niri, make)` builds a runtime on a given
   evaluator; `Runtime::with_niri` is the interpreter's.
2. **Shared nodes.** `kachel_ir::nodes` holds the logic that the interpreter and the JIT both run for the UI nodes:
   `new_state`, `new_derived`, `read`, `read_untracked`, `write_state` (E0510), `value_eq`, `binding`, `element_words`,
   `region_words`, `children_words`. Each backend calls these; a difference between them is a bug in the caller.
3. **JIT helpers.** Compiled code reaches the session through the context (`JitCtx.state`, a pointer to the session's
   `SessionState`, which the `JitEvaluator` keeps in a box). The helpers are `extern "C"` functions with the context first:
   `kachel_jit_new_state`, `kachel_jit_new_derived`, `kachel_jit_signal_read`, `kachel_jit_write_state`,
   `kachel_jit_binding`, `kachel_jit_element`, `kachel_jit_children`. Regions (`if`, `match`, `for ... key`, `in_place`)
   select their branch closures in compiled code. A `derived` value is a closure object run through `CtxHost`
   (`Host` over the context). The context is one per session, not one per run.
4. **Entries.** A session calls a component body and the defaults of its props by function, so these are the entries
   of `monomorphize` for a render (`component_entries`). Closures are called through their adapters.
5. **Closure words.** A closure object of compiled code keeps an instance key in its function word, not a program
   `FnId`. `JitEvaluator::function_of` maps the word back through a table built from the mono instances, so a
   `for ... key` with a duplicate key gives the E0508 placeholder on the JIT too (it crashed before).
6. **One program thread.** The JIT's objects and layouts are per thread (`kachel_rt`), so a session's code runs on the
   thread that owns the session. `kachel render` runs the whole runtime on one thread: the interpreter's 512 MiB stack
   for `interp` and `both` (both runs the interpreter too), and `kachel_jit::PROGRAM_STACK` (64 MiB) for `jit`. `run`
   and `test` keep their current threads; `run` moves to one thread per runtime in M3-20.
7. **CLI.** `kachel render --backend=interp|jit|both` (default `interp`; the default stays until M3-24). The JIT compiles
   the program before anything runs: a construct it refuses is E0017 at the construct, in the caller's file. A call of a
   standard library intrinsic whose native the JIT does not compile is refused at the call, so `main.kl:4:9` names the
   `time.format` call and not the intrinsic's (file `""`). `both` renders on each backend and compares the stderr (the
   program's output, then its panics), the exit code, the scene JSON and the PNG. The first difference is E0018 (ADR
   0040): `stderr`, `exit` or `scene` by line, or `png` by its first differing pixel (`kachel_render::first_pixel_difference`).
8. **Refusals.** `kachel_jit::refuse_components` is removed with its four calls: a program with components compiles on the
   JIT. The fixtures `run/backend_both_unsupported` and `run/backend_jit_unsupported` use `time.now` and `time.format`
   now, which the JIT refuses until M3-20.
9. **Golden harness.** The JIT pass runs `render` cases as it runs `run` and `test` cases: the same stdout, stderr and
   exit code, and the same artifacts (`out.png`, `out.json`). Blessing does not run the JIT pass, because its command
   would overwrite the artifacts. Five render cases use the time and niri services and are listed in
   `jit_unsupported.txt` under "M2 services, M3-20 (#70)": `clock_fake`, `time_after_binding`, `niri_advance`,
   `niri_workspaces`, `niri_unknown_event`. Every other `render/` case passes on both backends. The panic placeholder on
   both backends is covered by `render/panic_child` (a division by zero) and `render/for_duplicate_key` (E0508).
10. **Language reference.** The `render` entry of `docs/LANGUAGE.md` lists `--backend=interp|jit|both`. The `run` and `test`
    flags stay out of that file, as ADR 0040 point 10 says.

## Consequences
- A UI bug that differs between the backends shows as E0018 with `kachel render --backend=both --json`, without a window.
- The five service render cases and the time and niri natives stay on the interpreter until M3-20 (#70), which also
  puts the event loop, the sources and the inspector on the JIT.
- Until M3-20, `kachel run --backend=jit` and `--backend=both` refuse a shell program (one with components) before anything
  runs: E0017 "the event loop (a shell program) is not yet supported by the JIT", at the first component (`shell_refusal`,
  golden `run/shell_jit_refused`). A silent run of `main` without its shell would be worse than the refusal. Programs
  without components, and timers that `main` starts (`time.after`), still run on the JIT without an event loop: the
  refusal does not cover them yet; M3-20 must make `run` use a session and an event loop on the JIT.
- The E0017 of a refused native now points at the call (`file:line:col` of the call in the program).
- `Runtime::with_evaluator` takes the fake niri, and `kachel_ui::render` takes the runtime from its caller
  (`Options` has no clock or niri).
- Tests: the session tests on the JIT (`kachel-jit/src/session_tests.rs`) compare values, panics, output, object counts and
  element trees with the interpreter; `first_pixel_difference` has unit tests in `kachel-render`.
