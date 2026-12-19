# 0034: Hot reload of a shell

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-19)

## Context
M2 ticket #31 lets a shell change while it runs (SPEC 10.6): an edit of the project is checked, and a program without errors
replaces the running one, keeping the state of components whose place and type did not change. The runtime borrows the
program for its whole life (ADR 0025), so a new program cannot be put into a running one. The inspector (ADR 0031) drives
the reload in tests: the clock is held with `--inspect-socket`, and `time.advance` runs the debounce.

## Decision
1. **Watching.** `kachel run` of a shell watches the project directory (or the directory of the file) recursively for
   `.kl` files with inotify. The watch starts at the first surface, as the inspector socket does. Hidden directories are
   skipped. It is a calloop source (`Runtime::watch_files`); the inotify descriptor is read through a duplicate that the
   loop waits on. `--no-reload` turns it off.
2. **Debounce.** Each change calls `on_change` (`reload.status` shows `pending`). The check runs 100 ms after the last
   change, on the loop clock: a named timer (`Sched::debounce`) that a new change restarts.
3. **Check.** The project is analysed as `kachel run` does, and lowered. With errors, or without a `main`, the running
   version stays, the report is printed on stderr (JSON with `--json`) and kept as the last reload's result.
4. **Generations.** A check without errors ends the generation: the shell stops its loop, its state is kept (decision 6),
   and the driver starts the next generation. The new generation has a new runtime and a new shell on the same backend;
   the old runtime is dropped first, so its timers and processes end before the new `main` runs. The generation number
   starts at 1 and goes up by one per successful reload.
5. **Surfaces.** A surface of the old generation on the same output and anchor is reused: it is the same backend surface,
   and its frame count goes on. A surface that the new `main` does not reopen is closed after the first pass over the loop.
6. **State.** A component keeps a `state` if its path, its component name, the state's name and its printed type are the
   same. The checker prints the type of each state (`Model::state_types`). The value travels as JSON (`to_json_value`) and
   is decoded with the new schema; it is applied when the instance is built. A state without a JSON form is not kept.
   `derived` values are recomputed.
7. **Inspector.** `reload.status` gives `{"generation", "pending", "ok", "diagnostics"}`; `tree` results carry
   `"generation"`. The reload runs after the loop has answered a request, so the answer that moves the clock is sent first.
8. **Watch failures.** A directory that inotify cannot watch is reported once as W0010 ("hot reload cannot watch <dir>: <os
   error>") and the scan goes on. A queue overflow (`IN_Q_OVERFLOW`) counts as a change, so the project is checked again.
9. **Panics across generations.** The callback panics of earlier generations are printed at the end of the run whatever
   the last generation ended with, and the exit code is 101 when any callback panicked.

## Deviations
- The fake clock and the fake niri service start again with each generation, since the runtime is new. A run that reloads
  under `--fake time` restarts its virtual time at the start of the clock.
- A reused surface keeps the size it was opened with, as ADR 0030 says for an output's size change. The backend has no
  resize.
- A surface that a timer or a later output change opens after the first pass of the new generation is not reused, so it
  is opened again. Outputs given at the start (headless, Wayland) are opened in that first pass.
- An edit made in the moment between two generations is not seen: the new watch starts after the new `main` has run.
- The inspector socket is closed and reopened at a reload. A request that arrives in that gap is refused and the client
  retries.
- A failed check prints its warnings with its errors. A successful one drops its warnings.

## Consequences
- New modules: `kachel-ir/src/watch.rs` (inotify with `libc`, no new crate) and `kachel-ui/src/reload.rs`. The shell's loop
  and the driver (`kachel-cli`, `run_shell`) gained generations.
- The sema model has `state_types`; the IR's `NewState` and `Declared` carry the printed type.
- No new diagnostic codes: a failed reload reports the diagnostics of the check, which already have codes and goldens.
- Tests: `crates/kachel-cli/tests/hot_reload.rs` drives a headless shell through its socket (a text edit, a type error,
  state kept and reset, a bar reused, `--no-reload`). `watch.rs` tests the inotify watch.
- The reload check runs with the loop's own file reads on the same thread as the shell; it blocks the shell for the time
  of the analysis.

## Amendment (2026-12-19, decided by the user)
With one runtime value layout (ADR 0036), a reload keeps state by handing the value itself to the new generation, not
through JSON: a state whose name, component path and printed type are unchanged keeps its value, closures and regexes
included. A closure kept this way holds its old compiled code alive (ADR 0035, point 10). The fake clock and the fakes
of services keep running across generations instead of starting again. Decision 6 and the first deviation change
accordingly; done in the hot reload ticket of M3.
