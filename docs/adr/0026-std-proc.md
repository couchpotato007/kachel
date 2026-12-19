# 0026: std/proc: argv commands, sources and the process runtime

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-19)

## Context
M2 ticket #25 adds `std/proc` (SPEC 9.3): one-shot runs with stdin, environment and working directory, and a source of
the stdout lines of a long-running command that restarts with backoff (`pactl subscribe`). ADR 0025 built the event loop,
the sources with owners, and the fake clock. The processes need the same: a source keeps its owner, a child runs on
worker threads, and its events enter the loop.

## Decision
1. **Options and output.** `proc.Options = {stdin: string, env: [(string, string)], cwd: string}` and
   `proc.Output = {stdout: string, stderr: string, status: int}` are structural aliases (ADR 0016). `proc.defaults` is
   `{stdin = "", env = [], cwd = ""}`; an empty cwd is the current directory, and env entries are added to the inherited
   environment. `status` is the exit code, or `-N` for signal N; a non-zero status is `Ok`.
2. **Errors are values.** A missing executable gives `Err("proc: <argv0>: <OS error text>")`, an empty argv gives
   `Err("proc: empty command")`, and output that is not UTF-8 gives `Err("proc: <argv0>: output is not UTF-8")`. Only
   `proc.lines` with an empty argv panics, with E0512, because it has no value to give.
3. **Kachel wrappers over raw intrinsics.** An intrinsic cannot name a record alias of its package, so `run`, `spawn`
   and `lines` are Kachel functions that pass the fields of `Options` to the raw intrinsics `run_raw`, `spawn_raw` and
   `lines_raw` (non-public, ADR 0017). `run_raw` returns a type variable: the wrapper's annotation gives the `Async`, and
   the runtime builds the `Pending` or `Done` variant of the prelude.
4. **Sources and actions.** `run` and `lines` are sources with the identity of `time.now` (ADR 0025): the owner, the call
   site and the arguments (argv, stdin, environment, cwd, and keep for `lines`). A `run` starts its process when it is
   first read and is not run again while its source is open. `spawn` starts a process each time it is called, and is
   not allowed in a binding (E0510, as `time.after`).
5. **Lines.** Every stdout line is delivered in order, one event each, and the source keeps the last `keep` lines
   (`keep` below zero counts as zero). Lines are decoded lossily; `stderr` of a `lines` source is discarded. On exit the
   process restarts after a backoff of 1s, doubling up to 30s; a process that ran at least 10s resets the delay to 1s.
   The restart is a timer of the loop, so it follows the fake clock under `--fake time`.
6. **Runtime.** A child is started on the program thread, so that a missing executable is reported at once. Its stdin
   is written and its pipes are read on worker threads, which post `(process id, event)` through a calloop channel;
   program code never blocks. A failed start is queued as the process's `Done(Err)`.
7. **Fake clock and children.** While a child runs, the fake clock does not move: the loop waits for the child's events
   first. Otherwise the output of a run would depend on the speed of the process. This is a deviation from ADR 0025,
   which moves the clock to the next timer; a long-running child under `--fake time` holds the run until it exits.
8. **Killing.** Closing a source (its owner is destroyed) kills its child with SIGTERM and cancels its restart. At the
   end of a run, the children still running are killed. The pid is the one of the child the worker still waits for.
   Each child leads its own process group and SIGTERM goes to the group, so grandchildren die too. The worker sets a
   shared "reaped" flag right after it reaps the child, and a reaped child is not signalled. A `lines` source has at
   most 1024 lines waiting in the loop (a worker takes a credit per line, the loop gives it back), and a line keeps at
   most 64 KiB; the rest of a longer line is dropped up to its line break.
9. **Diagnostics.** E0512 (`proc.lines` with an empty argv). E0510 applies to `proc.spawn` in a binding; its message
   names the call.

## Deviations
- A `spawn` callback is a handler: it runs in the loop, not where the process exits, and its panic is reported with
  the others and aborts only that callback (ADR 0009).

## Consequences
- The raw intrinsics take the fields of `Options`, so a change of `Options` changes only the Kachel wrappers.
- Output of runs with several processes is in the order the events arrive, which depends on the processes. Goldens use
  one process at a time, or a chain of callbacks.
- `libc` is a dependency of `kachel-ir`, for SIGTERM.
