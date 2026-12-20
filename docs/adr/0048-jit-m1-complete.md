# 0048: The M1 language on the JIT (M3-16)

Date: 2026-12-20 · Status: accepted (proposed by Claude, accepted by the user 2026-12-20)

## Context
ADRs 0043–0047 brought strings, natives, tuples, records, enums, `match`, `try`, arrays, ranges, maps and `for` to the
JIT. Issue #66 (M3-16) finishes the M1 language on it: `assert`, `panic`, the stack of every panic kind, the built-ins
as values, the unit value, `test` blocks under `kachel test --backend=jit`, and the M1 goldens and LANGUAGE.md blocks
on both backends. The interpreter stays the oracle (ADR 0035). `jit_unsupported.txt` went from 42 to 27 lines: the 15
removed cases are the twelve M1 goldens of the ticket and three `test` goldens (`test/text_all`, `test/json_mixed`,
`test/project_json`, whose blocks use `assert` and `panic`).

## Decision
1. **`assert(cond)`** (a direct call, `ExprKind::Assert`) is a conditional trap: a false condition raises E0504 with
   `assertion failed: TEXT` at the assert, with the interpreter's message and span.
2. **`panic(msg)`** raises E0505 with the text of the string. The runtime helper `kachel_jit_panic_text` copies the message
   at the call, so the string is released after it and before the function returns.
3. **Unit** is a value of no words. `==` and `!=` on unit are the structural comparison (`value_ops::eq` on no words is
   true), and unit is accepted as the argument of a native (`show(())`) and by `print` (`()`).
4. **`print`, `assert` and `panic` as values** are closures with the built-in function word `BUILTIN_FUNCTION`
   (`u64::MAX`, which no function key has). Their bodies are written by `FnCompiler::intrinsic_wrapper`. Their panics are
   raised at the call, as the interpreter's `Machine::fail` does.
5. **Frames of a built-in's panic.** A panic whose only frame has no file (an intrinsic) is reported at the call in its
   caller. This is decided at run time by `kachel_jit_push_frame`, not by the call site, because a closure value does
   not know at compile time what it calls.
6. **A tail call of a closure of a built-in** is an ordinary call on the JIT. The interpreter keeps the caller's frame
   for a built-in (it does not replace it, as it does for a Kachel function), so the JIT tests the function word of the
   closure at the tail call and, for `BUILTIN_FUNCTION`, calls it and pushes the caller's frame when a panic is pending.
   Other closures keep the tail call (SPEC 7).
7. **`kachel test --backend=jit`** runs the `test` blocks on the JIT with the same reporting. A test of
   `crates/kachel-cli/tests/test_json_parity.rs` compares the `--json` output of both backends (passing, failing and
   panicking tests) with `duration_ms` normalised.
8. **LANGUAGE.md** blocks: every `kachel run` block runs on both backends with the same output. `JIT_SKIPPED` in
   `crates/kachel-cli/tests/language_md.rs` lists the blocks the JIT does not run yet, each with its reason. An entry
   that matches no run block fails the test. Three entries now: the polymorphic recursion of `wrap` (pending user
   decision, ADR 0044) and the json and re blocks (M2). The list must be empty when M3-19 and M3-20 are done.
9. **Polymorphic recursion** stays refused by mono (ADR 0044). `run/polymorphic_recursion_annotated` stays in
   `jit_unsupported.txt` under a comment that names the pending decision.

## Deviations
1. The E0017 examples of the JIT's own unit tests (`dump_refuses_an_unsupported_construct_like_run` and
   `an_unsupported_construct_is_refused_before_anything_runs`) used `print` as a value, which is compiled now. They use
   `time.format`, an M2 native, as the construct the JIT refuses.
2. The `test` goldens of `test/text_all`, `test/json_mixed` and `test/project_json` are M1 cases (their blocks are
   `assert` and `panic`); their names do not say so.

## Consequences
- Every M1 golden case passes on both backends. The M2 cases stay listed (json, re, proc, time, niri, shell).
- A tail call of a built-in value no longer reuses the caller's frame. The cost is one compare per closure tail call.
- The E0017 fixtures of ADR 0047 are unchanged; they need a test-only refusal at M3-24.
