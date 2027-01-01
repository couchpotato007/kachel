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

## Built (#338)
Status: proposed (decided by Claude, for review)

- The zone of a real clock (`Sched::zone`, `time::zone_of_clock`): the fake clock's zone; else `TZ` when it is set (an unknown
  name is UTC, as before); else the zone that `/etc/localtime` names. `KACHEL_LOCALTIME` replaces the path for tests.
- The name comes from the links: each link is followed in turn (at most 16; a relative target is relative to the directory of
  its link) up to the first target with a `zoneinfo/` part. What follows it, without a leading `posix/` or `right/`, is
  parsed by `parse_zone`. NixOS's `/etc/localtime -> /etc/zoneinfo/Europe/Berlin -> /nix/store/...` gives `Europe/Berlin`.
  A missing file, a broken link, a loop, a link to a name that is no zone, and a plain copied file give UTC, with no panic
  and no message. The content of the file is not read (`time::zone_of_link`, unit tests in `kachel-rt`).
- Following (`crates/kachel-ir/src/zone.rs`): a run with a real clock, without `TZ`, whose program contains `time.format`
  (`Program::uses_time_format`, static as `uses_clipboard`) watches the path with the inotify code of `follow.rs` (the
  directories on the way and the entries that decide it). The watch is a source of the event loop that only wakes it: it is
  not part of `idle`, so it keeps no run alive and causes no wake-up at rest. Each generation opens its own watch.
- On a change that gives another zone: the zone is installed on the program thread (`install_zone`), then
  `Signals::mark_all` marks every live memo and binding stale and the normal flush runs them. Bindings are pure, so no
  dependency on the zone is tracked; an unchanged value goes no further. The same zone again does nothing.
- Tests: the unit tests of `zone_of_link`; `Signals::mark_all` in `signal.rs`; `crates/kachel-cli/tests/clock_zone.rs`
  (link replaced by rename, link deleted, link back, and `TZ` set keeps its zone; both backends); golden `run/time_zone_env`
  (`TZ` comes before the file of the system). The golden harness and `common::kachel` set `TZ=UTC` unless a test sets a zone.
- Not covered: a golden cannot show the system's zone or a missing file, because the harness sets `TZ`; the integration test does.

## Built (#348)
Status: proposed (decided by Claude, for review)

- **The fake clock has `events`** (`--fake time=FILE`): `{"after_ms": N, "to": RFC 3339}` sets the wall clock at that virtual time, and
  `{"after_ms": N, "tz": IANA}` changes the zone. An event has one or both; a negative `after_ms`, a bad time or zone, no `to` and no `tz`, and
  an unknown field are E0009 with the place (`events[1].tz`). `until` and `clock.advance` stay in virtual time, counted from `start`.
- **The timers run on the virtual time.** A jump of the wall clock moves only `time.current`, `time.now` and `time.format`; a timer
  of a fake clock is due from the virtual time, as the monotonic clock of a real run does (`Sched::timer_now`). `Runtime::clock_ms` is
  the virtual time of a fake clock, and the render side (`advance_to`, `settle`, `wait`, `move_clock`) steps on it, so that a jump never
  moves the frames backwards.
- **A zone change of a fake clock** is a scheduled `Action::Zone`, the one a real change of `/etc/localtime` uses: the zone is
  installed, and every memo and binding runs again (`zone_changes`).
- **A reload carries** the wall clock (`Fake::offset`), the zone at that time and the events that are still to come (`Fake::carried`).
  `Fake::new(start, until, zone)` builds a clock without events.
- The `E0009` explain names `events` and their errors; the guide of `kachel/nightlight` shows an example (ADR 0121, #348).
- **Test**: the unit test `a_fake_clock_jumps_and_changes_its_zone_at_its_events` in `kachel-ir`; the golden `inspect/nightlight_follow`
  (both backends) moves the clock with a jump and a zone change.

