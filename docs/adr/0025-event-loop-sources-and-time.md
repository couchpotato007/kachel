# 0025: Event loop on calloop, sources with owners, the Time type and fake time

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-19)

## Context
M2 ticket #24 adds the event loop of SPEC 7, asynchrony (SPEC 9.2) and `std/time`. ADR 0008 decides that a slow
operation is a source or an action with a callback, and ADR 0009 that a handler's panic is reported and the shell
goes on. The shell needs the time as its first source, and agents need a clock they can script (`--fake`, SPEC 9.1).

## Decision
1. **Loop.** One poll-based loop on the program thread, the `calloop` crate (the same one smithay-client-toolkit uses
   for the Wayland backend, ticket #30). `kachel_ir::Runtime` owns the session of the interpreter and the loop; `kachel
   run` and `kachel render` both use one. A timer is a calloop timer source. Later tickets add fd sources (niri socket,
   inotify) and channels from worker threads.
2. **Frame.** An iteration handles the ready events in order (handlers, source updates), then `signal::flush`. Layout
   and render come after that in the shell (SPEC 10.4); the hook is added with the surfaces (#28).
3. **Run end.** `kachel run` ends when `main` has returned and nothing is pending: no timer, and no due event. A live
   source has a timer, so it keeps a real-time run alive; a fake clock makes the run finite with `until`.
4. **Fake clock.** `--fake time=FILE` with `{"start", "tz", "until"}` (RFC 3339 times, IANA zone, UTC by default, `until`
   default start + 60s). The clock does not wait. When nothing is ready, it jumps to the earliest timer. Fake timers
   wait in a heap ordered by (due time, creation order) and enter the queue one at a time; the calloop loop is not used
   for them. The order is therefore the same in every run.
5. **Sources (SPEC 9.1).** Calling `time.now(interval)` opens a source. Its identity is the owner (the component
   instance whose body or binding runs, or `ROOT_OWNER` for `main` and handlers), the call site (function and span), and
   the interval. A second call with the same identity reads the same cell. The cell holds the start of the current
   interval and a timer writes the next start when it is due. A source is closed when its owner is destroyed (the UI
   calls `Session::release_owner`), which cancels its timer. A read of a source is tracked like a `state`, and the
   scene names the dependency `source time.now(1s)`.
6. **Time.** `Time` is a built-in type: `i64` milliseconds since the epoch. It shows as RFC 3339 in UTC, compares and
   hashes like an int, and is an integer in JSON. Arithmetic: ADR 0107 (`time.current`, `time.between`, `time.plus`). `time.format` uses `chrono` with `chrono-tz`: the zone is the fake
   clock's (UTC if it names none) or else that of `TZ`. An invalid format gives `<invalid format>`, never a panic.
7. **Actions.** `time.after(d, callback)` schedules the callback once as a handler, with `ROOT_OWNER`. Its panic is
   reported and aborts only that callback; the run goes on and ends with exit code 101. Calling it in a binding is E0510.
   A timer cancelled after it was queued (by a re-armed debounce, say) does not run.
8. **Async.** `Async[a] = Pending | Done(a)` is a prelude enum. No source of this milestone yields it; `std/proc`
   (later in M2) is the first one.
9. **Diagnostics.** E0009 (a fake time file cannot be read or parsed), E0010 (no fake for a service, or a malformed
   `--fake`), E0511 (`time.now` with an interval that is not positive).

## Deviations
- A source opened in a handler or a callback belongs to the program, not to the component that made the callback. It
  lives until the run ends.
- `kachel test` runs its tests without the loop: a test does not wait for its timers.
- Fake timers do not go through calloop (see 4). Real timers do.

## Consequences
- Components keep one owner per source, so a destroyed branch or item stops its timers (checked by an integration test
  in `kachel-cli`).
- A program that opens a source in `main` never ends in real time. Agents use `--fake time=FILE` with `until` for
  finite runs, and the same file drives `kachel render`.
- `kachel run` reports the panics of callbacks after the run, in order; they are not interleaved with the output.

## Amended for M17 (decided by the user, 2027-01-01)
Without `TZ` the clock was UTC. It now takes the zone of `/etc/localtime`, and follows a change of it while the shell runs. A `TZ` that is set still
comes first, and the fake clock is unchanged.
