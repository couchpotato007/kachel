# 0040: `--backend=both` and the backend-mismatch diagnostic (M3-02)

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-20)

## Context
ADR 0035 makes the interpreter the oracle of the JIT, and ADR 0039 compares the backends in the golden harness: a case
that the JIT supports must print the same as the interpreter, byte for byte. That check runs only in the test suite. An
agent that finds a JIT bug needs the same comparison from the command line, with the first difference named and both sides
shown, in a form it can read (ADR 0010). SPEC 11.3 asks for `--backend=both` on `run`, `test`, `render` and headless
runs; this ticket covers `run` and `test`, and `render` and the headless runs follow in M3-20.

## Decision
1. **`--backend=both` on `kachel run` and `kachel test`.** It is the third value of `--backend`, next to `jit` and `interp`.
   The program is compiled by the JIT first, so that a construct the JIT refuses is reported before anything runs. The
   error is E0017 printed as `--backend=jit` prints it, on stdout with exit code 1; it is not a mismatch. Then `main` (or
   each selected test) runs on the interpreter and on the JIT, each with its stdout, the text it writes to stderr (a panic,
   in the form `kachel run` prints) and its exit code (101 for a panic) captured. The two runs are compared in the order
   stdout, stderr, exit code.
2. **Programs run twice.** The interpreter and the JIT each run the program once, so a program's side effects happen twice.
   Only the interpreter's output is written: when the runs agree, its stdout and stderr are written once and the process
   exits with its exit code. Programs with side effects beyond `print` are not in the JIT's subset (ADR 0039, point 8), so
   the double run only affects programs the JIT accepts, which print and compute.
3. **`both` takes a program without a shell.** The JIT refuses components, so a shell program is E0017 under `both` as
   under `--backend=jit`. `run --backend=both` with `--headless`, `--snapshot`, `--inspect-socket`, `--fake` or
   `--fake-log` is a usage error: those flags have no meaning for a run without a shell.
4. **Mismatch.** A difference is the diagnostic **E0018** "backend mismatch" (`crates/kachel-diag/src/registry.rs`, with an
   explain text in the style of E0017). Its message names the first differing stream and its 1-based line, for example
   `the interpreter and the JIT differ on stdout at line 1`. Its notes show both sides of that line (`interp: ...`,
   `jit: ...`; `<no line>` where a side has no such line). The exit code is 1. Its position is the file that was run, at
   1:1 for a run, and the test's declaration for a test.
5. **Human form on stderr, JSON on stdout.** The human form of E0018 goes to stderr, so that the stdout of a program is
   not mixed with it. The JSON form is one line on stdout, as the other JSON reports are.
6. **JSON shape.** The diagnostic object of E0018 has the fields of every diagnostic (`code`, `severity`, `message`,
   `file`, `span`, `labels`, `notes`, `fixes`) and three more: `"interp"` and `"jit"`, each `{"stdout", "stderr", "exit"}`
   with the whole captured text of that backend (for `test`: the test's output, its panic line and `0` or `1`), and
   `"first_difference": {"stream", "line", "interp", "jit"}`. `stream` is `stdout`, `stderr`, `exit`, or `test`; `line` is
   1-based; `interp` and `jit` are the line on each side, `null` where a side has no such line. For `exit` the line is 1 and
   the values are the exit codes as strings. The exit codes in `"interp"` and `"jit"` are strings too, so that every exit
   value in the mismatch has one type.
7. **`kachel test --backend=both`.** The selected tests are compiled once, then each runs on the interpreter and on the
   JIT. The tests are compared in order: a test differs when its output, its panic line or its pass/fail differs (durations
   are not compared). The first differing test is reported with the stream `test`. Its `line` is the test's line in the
   human report of `kachel test` (one line per passing test, the status line and the frames for a failing one), and the
   same number is used in JSON. Its two sides are one line each: `exit N; stdout "..."; stderr "..."`.
8. **The fault switch.** `KACHEL_JIT_FAULT=print_plus_one` makes the JIT print every `int` plus one. It is read once when the
   JIT compiles the program and is test-only: it exists so that the golden cases can provoke a mismatch on purpose. It is
   documented as test-only at the field that holds it (`crates/kachel-jit/src/runtime.rs`).
9. **Golden harness.** A case directory may have an `env` file with `NAME=VALUE` lines, which the case's command gets as
   environment variables (the harness reads it, see `crates/kachel-cli/tests/golden.rs`). The JIT differential pass (ADR
   0039, point 9) skips a case with an `env` file, because such a case sets the fault switch on purpose. The cases are `run/backend_both_same`,
   `run/backend_both_mismatch`, `run/backend_both_mismatch_json`, `run/backend_both_unsupported` and
   `test/backend_both_mismatch`.
10. **Not documented.** `--backend` is a test tool (SPEC 11.3, user story 27), so `docs/LANGUAGE.md` does not describe it.

## Consequences
- An agent can find a JIT bug with one command, `kachel run --backend=both --json PATH`, and get the first difference
  with both sides as data.
- Each run of `both` executes the JIT and the interpreter in one process. The cost is the sum of both runs; the budget of
  M3 is not checked here.
- The fault switch is a second way for the JIT's behaviour to change. It is read only by the JIT, and only when set, so a
  normal run is unaffected; the golden cases that set it are the only ones that use it.
- A mismatch of `both` is a JIT bug by definition, because the interpreter is the oracle. E0018 says so in its explain text.
