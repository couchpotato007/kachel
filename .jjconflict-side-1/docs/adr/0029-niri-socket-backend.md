# 0029: The niri socket backend, the backend trait and the connection model

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-19)

## Context
M2 ticket #27 makes `kachel/niri` (ADR 0027) work against a real niri: the state comes from `$NIRI_SOCKET`, its actions go
there, and the service runs on the loop (ADR 0025) without blocking program code (ADR 0026 §6 for the worker threads). The
fake of #26 and the real backend are the same service, so the backend is a choice behind one trait, and ADR 0027 §4 defers
that trait until a second backend exists.

## Decision
1. **Backend trait.** `niri::Backend` has the methods `start` (before the first read or action of the service), `connected`,
   `act`, `outputs_changed`, `retry`, `lost` and `warn_ignored`. `FakeBackend` (`--fake niri=FILE`) and `SocketBackend`
   (`niri_socket.rs`) implement it. The service's state (`Niri`: outputs and niri's `EventStreamState`) stays the same for
   both. The backend lives in `Sched::niri_backend` and is taken out while a method runs (`Sched::with_backend`), so the
   method can use the loop (timers, sources, the state) without a second borrow.
2. **Selection.** With `--fake niri=FILE` the backend is the fake. Without it, the backend is the socket at `$NIRI_SOCKET`.
   When that variable is not set there is no backend (W0002): the sources are empty and the actions do nothing, and nothing
   is retried.
3. **Lazy start.** The socket backend connects before the first read or action of the service, not when the run starts.
   A program that does not use `kachel/niri` makes no connection and prints no warning.
4. **Initial state.** The start is synchronous and bounded (2s per read or request). It sends `EventStream`, reads niri's
   `WorkspacesChanged` and `WindowsChanged`, and applies them before the program continues, so the first read sees the
   state. Every line after them is queued as an event of the loop, in order, so the output does not depend on how the bytes
   were read. The outputs are requested on a connection of their own at the same time.
5. **Event stream.** The connection is non-blocking and watched by a calloop source (level-triggered). Each complete line
   is parsed as a `niri_ipc::Event` and queued as `Action::Niri`. A line that does not parse, or an event the service
   cannot apply (the same check as the fake, `Niri::apply`), is skipped with W0006: no event can make the service panic.
6. **Outputs.** niri-ipc has no outputs event, so the outputs are requested again on every `WorkspacesChanged` (outputs
   change with the workspaces). The answer comes back to the loop like any answer.
7. **Requests.** An action or an outputs request runs on a worker thread with its own connection and a 2s timeout. The
   answer (`Answer`) is posted through a calloop channel. A request that is not answered yet keeps the loop waiting, as a
   running child does (ADR 0026 §7). A refused action is W0005 with niri's message; a failed outputs request is W0004.
8. **Connection loss and retry.** A connection that cannot be made, or ends, is reported once per outage (W0004). The next
   try is an event of the loop after a backoff of 1s, doubling to 30s; a connection that works resets the backoff and ends
   the outage. Under `--fake time` the retries follow the fake clock, so a run with a missing socket ends at its `until`.
   The state of the last connection is kept while there is no connection.
9. **Liveness.** `kachel run` (`run_main`) keeps the loop waiting while a connection is open: a shell with a live niri does
   not end after `main`. With the real clock the loop waits for the socket. With a fake clock an open connection counts as
   busy, like a child (ADR 0026 §7): the clock does not move until niri sends something or the connection ends. `render`
   without `--advance` takes its snapshot after the start, so it has the initial state. `render --advance` (`run_pending`)
   does not wait for an open connection; it runs the timers and requests that are pending.
10. **Diagnostics.** W0002 now says that `$NIRI_SOCKET` is not set. New: W0004 (cannot connect, lost connection, outputs
    not read), W0005 (action refused or not sent), W0006 (line or event not used). W0003 stays for the fake.

- An incomplete line of the event stream longer than 1 MiB is a lost connection: W0004, then a reconnect with backoff.

## Deviations
- ADR 0027 §4 said the trait is written when there are two backends; it is written now, with the fake as its first
  implementation. The work order's `snapshot` is not a method: the state is read through `Niri::value`, which both
  backends share.
- The fd source uses the `Generic` source of calloop with its `NoIoDrop` file; the stream is only read on the loop thread.

## Consequences
- Tests need no niri: `crates/kachel-cli/tests/niri_socket.rs` runs `kachel run` against a mock socket that speaks niri-ipc's
  JSON (initial state, events, actions, loss and retry, a missing socket, lines that are skipped). Each test has its own
  directory, and every blocking read and every run has a timeout.
- The golden harness removes `NIRI_SOCKET` from the environment of every case, and a case may set variables in an `env`
  file (one `NAME=VALUE` per line). The cases `niri_socket_missing` and `niri_action_missing` use it with `--fake time`.
- A `kachel run` against a live niri does not end on its own. A program that should end while niri is connected needs
  `--fake time=FILE` with `until`, which then waits for niri's events until the connection ends (point 9).
