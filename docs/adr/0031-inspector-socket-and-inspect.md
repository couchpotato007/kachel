# 0031: Inspector socket, handler transactions and `kachel inspect`

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-19)
Amended by ADR 0032: the socket is also opened by a run on a Wayland display, and `--inspect-socket` needs no `--headless`.

## Context
M2 ticket #29 gives an agent a way to drive a running shell (SPEC 11.2, ADR 0010): read the tree, write state, click, take
screenshots. The loop (ADR 0025), the fake clock, fake niri (ADR 0027) and the surfaces of the headless backend (ADR 0030)
exist; this ADR fixes what the socket adds to them.

## Decision
1. **Socket.** A headless shell (`kachel run --headless`) opens its inspector socket when the program opens its first
   surface: `$XDG_RUNTIME_DIR/kachel/<pid>.sock`, or `/tmp/kachel-<uid>/<pid>.sock` without `XDG_RUNTIME_DIR`. The
   directory is created with mode 0700. `--inspect-socket PATH` gives another path; its directory must exist (E0015).
   Without `--headless` there is no shell and no socket: `--inspect-socket` is then E0010. The file is removed when the
   shell is dropped; a stale file at the path is replaced.
2. **Protocol.** JSON-RPC 2.0, one request per connection, one JSON object per line. The loop takes the connection between
   two iterations (`Runtime::watch_listener` keeps the run alive). The shell first runs the request, then settles and
   renders (as after an event), then sends the answer, so an answer shows the frame that follows the request. Errors:
   standard codes (-32700 parse, -32600 request, -32601 unknown method, -32602 params) and -32000 for an error with a
   diagnostic. A diagnostic error has `data` with `code` and `message`; a panic's `data` is the panic's JSON (its `code`
   and `message` among its fields).
3. **Methods.**
   - `tree {surface?}`: `{"surfaces": {"bar-OUTPUT": <scene>}}` as `kachel render` writes the scene, with `frames`.
   - `state.get {path}`: `{"state": {...}, "derived": {...}}` of the component at `path` (ADR 0024 paths).
   - `state.set {path, name, value}`: writes the state as `--state` does; E0006, E0007 and E0008 as there.
   - `screenshot {surface, node?}`: `{"png": base64, "w", "h"}` of the last frame of the surface, or of the part that
     `node` covers (logical bounds times the scale).
   - `click {surface, x, y}` or `{surface, node}`: runs the `on_click` of the topmost node at the point (x, y in logical
     pixels of the surface), or of the node itself. The result is `{"clicked": path}`, or `null` if no handler was there.
   - `time.advance {ms}`: moves the fake clock forward by `ms`, running the timers due on the way in order. E0014 for a real
     clock.
   - `fake.log {service}`: the actions of the fake of the service so far, as an array of the `--fake-log` lines. E0010 when
     the service has no fake in the run.
4. **Node index paths.** The first segment `0` is the surface root itself; each further segment is an index into the
   `children` array of the node before it, as in the scene JSON. So `0/2/1` is the second child of the third child of the
   root.
5. **Handlers are transactions.** A handler runs with the writes to state logged (`Session::begin_writes`). If it panics,
   every write is undone (`rollback_writes`, the old values, latest first) and the panic is reported on stderr at once
   (`--json` as JSON) and returned as the error of the request. Actions the handler already made (for example
   `niri.focus_workspace`) are not undone. A handler that completes keeps its writes.
6. **Fake time under the inspector.** A shell with an open inspector socket is kept alive by it (the loop waits for
   connections). With `--inspect-socket`, the fake clock is also held: it does not move on its own when idle, and only
   `time.advance` moves the virtual time, so an agent drives time deterministically. The run then ends only when the
   driver ends it (for example by killing the shell). Without `--inspect-socket` (the default socket) the clock behaves as
   in ADR 0025: a headless run with `--fake time` ends at its timers and `until`, as the snapshot goldens of ADR 0030 need.
   This deviates from the work order, which held the clock for the default socket too; see Deviations.
7. **Panics of requests.** A panic of a request's handler, or of a timer that `time.advance` runs, is reported on stderr
   as it happens and does not change the exit code of the run.
- A request line is read up to 1 MiB; a longer one is answered with a JSON-RPC parse error and the client is dropped. An answer
  is written with a 5 s timeout, so a client that does not read is dropped and does not hold the loop.

## Deviations
- The fake clock is held only with `--inspect-socket` (decision 6). Holding it for the default socket as well made every
  headless run with `--fake time` wait forever, which breaks the finite snapshot runs of ADR 0030 (golden
  `shell/headless_snapshot`).
- The request is read on the loop's thread, with a read timeout of five seconds. A client that connects and sends nothing
  blocks the shell for at most that long.
- One connection carries one request. A client opens a connection per call.
- Coordinates of `click` are logical pixels of the surface, not of the output.

## Consequences
- The diagnostic codes E0011 (no socket), E0012 (several sockets), E0013 (the socket does not answer), E0014 (`time.advance`
  without a fake clock) and E0015 (the socket cannot be opened) are new. Each has an explain text and a golden case under
  `tests/golden/inspect/`.
- The golden harness has a case kind with a `steps` file (`tests/golden/inspect/session`): `cmd` starts the shell in
  the background with `{socket}` for its socket; each step line is a `kachel` command with `{socket}`; the transcript is
  compared, and the shell is killed at the end, also on failure. A step that is expected to fail starts with `! ` (the
  harness strips it before running): a step without it fails the case on a non-zero exit or an `error[` line, and a
  step with it fails the case when it succeeds.
- `fake.log` needs the recorded actions in memory, so the fake niri keeps them in addition to `--fake-log`.

## Amendment (2026-12-20, M4-08, decided by Claude, for review)
`pointer {surface, x, y | node, action}` with `action` `move|down|up|leave` drives the hover and pressed state of a
surface (SPEC 11.4, ADR 0033 point 5) and returns the hovered paths, the pressed path and the clicked path. `up` over the
pressed node runs its handler as `click` does. `click` stays: a press and release on its target that does not move the
pointer. Scene nodes carry `hovered` and `pressed`.

## Amendment (2026-12-21, M5-14, #121, decided by Claude, for review)
1. **Element `id`.** Every built-in element takes `id: str`, optional. The scene JSON shows `"id"` on a node that has one;
   it changes neither layout nor paint.
2. **W0015 duplicate element id.** `check` warns when two built-in elements of one component body have the same literal
   id, with both places. At runtime a surface whose tree has two nodes with one id is reported once per run and surface on
   stderr; `tree` gives that surface a `warnings` key (`code`, `id`, the `paths` of the nodes, in the node path form of
   decision 4 above). An exiting node and its subtree do not count (an element that leaves while its successor with the
   same id enters is no mistake). The run goes on.
3. **`find {surface?, type?, text?, id?}`.** At least one of `type`, `text`, `id` is required (else an invalid-params
   error). `type` is the node type as the scene writes it, `text` is a part of the `text` prop (case sensitive), `id` is
   equal. The result is `{"matches": [{surface, path, type, id?, text?}], "revision"}` in the order of the surfaces, then
   tree order.
4. **Revisions.** `tree` and `find` report `revision`, which starts at 1. It changes when the structure of the tree
   changes: an element appears, leaves (starts to exit) or is removed when its exit settled, a `for` is reordered, a
   surface opens or closes, a reload installs a new generation. It does not change for a text, a style, a prop value or a
   size, so a ticking clock or a click that only changes a text keeps it. The shell compares a hash of the structure (per
   open surface its id, name and tree: per node its ident, type, id, exiting flag and child count) before each request.
   Why the structure and not the writes: with a clock (`time.now(1s)`) every tick writes state, so a revision counted by
   writes was stale after a second, and an agent could never click with one. The node path is what an action names, and it
   is valid while the structure it was read from is the same.
5. **E0034.** `click`, `pointer` and `key` accept `revision`. When it is not the current revision, the action is not
   performed, and the error's data carries `code` E0034 and the current `revision`. Without `revision` nothing is checked.

## Amendment (2026-12-21, M5-15, #122, decided by Claude, for review)
1. **`clock.advance` replaces `time.advance`.** `clock.advance {by}` (ms, was `ms`) or `clock.advance {settle: true}` moves the
   fake clock as decision 3 above says; the behaviour is unchanged. `time.advance` is removed without an alias (M5 is not
   released). On a real clock it is still refused: E0014 is reused for this refusal, and its title is now "clock.advance
   needs a fake clock". The ticket asked for a new code; E0014 already is exactly this refusal.
2. **`wait {timeout?}`** (ms, default 5000) answers `{"waited": ms}` once the shell is idle: no surface's motion runs, and no
   timer of the program is due within a frame. On a fake clock it steps frames of `FRAME_MS` (the timers due on the way
   run) until idle; `waited` is the fake time that passed. On a real clock the request is parked: the loop answers it when
   the shell is idle, or when the real `timeout` has passed. A parked wait does not hold back other requests, and while a
   wait is parked the loop wakes once per frame; with none parked the loop is not woken. After `timeout` without idle the
   answer is E0035 ("the shell did not become idle within N ms"). `kachel inspect` waits for an answer for its 30 s plus a
   numeric `timeout`, so a long wait is not cut off as E0013.
3. **`logs {since?}`.** The run keeps a ring of the last 1000 log entries, `{seq, time, stream, text}`: `seq` counts from 1,
   `time` is the run's clock in ms, `stream` is `out` (what the program prints) or `err` (every warning, error and panic
   report of the runtime, the shell and the reload that goes to stderr). All of them are written through one module
   (`kachel-ir` `log`), and the text written is unchanged. `logs since=N` gives the entries with `seq` greater than N, and
   `next`: the last `seq` answered, or `since` itself when none came (the `next` to pass next time; 0 at the start).
4. **`reload`** runs a hot reload now, as the watcher does after its debounce, even when no file changed. The project is
   checked; on success the new generation is installed and the loop stops after the answer, so the driver runs the new
   program. The answer is `reload.status` after the reload, with `ms` and `compiled` null, as they are measured only
   when the new generation has started (`ok` false with the diagnostics when the reload failed, and the
   running version stays). A shell that does not reload (`--no-reload`) answers an invalid request.
5. **The inspector lives across a reload.** The socket, the connections waiting in its backlog, the requests not yet
   answered and the parked waits (with the time they waited so far) go on to the new generation: the socket file is never
   missing in between, and is removed only when the run ends. The new generation answers once its surfaces have their
   first frame, and it starts with the old revision + 1, so a revision read before the reload is refused (E0034).

## Addition (2026-12-25, #240): a node by its id
Status: proposed (decided by Claude, for review). Wherever a request takes a node path (`click`, `pointer`, `screenshot`), `#ID` names the
one node of the surface with this `id`. No node or several nodes with the id are an error (`E0025`); a node that plays its exit does
not count. An index path changes with every element that is added before the node, an id does not.

## Addition (2026-12-28, #277, part B2, decided by Claude, for review): the engine of a shell

The inspector reports the engine of the shell (ADR 0110). `backend` answers `{running, change, instances, reason}`:
`running` is `interpreter` or `jit`, `change` is `none` (no change made or asked for), `compiling`, `done`, `refused` or
`failed`, `instances` is the number the change compiled, and `reason` is the W0025 or W0011 diagnostic as JSON, or null.
`backend.change` asks for the change: the loop changes at the start of its next iteration, and the answer is the state as
it is at once. It acts only with `KACHEL_CHANGE_AT=ask`, and only while `change` is `none`. The kachel-ui side is plain
data (`Engine`): the command that runs the shell fills the state and reads the request. `kachel inspect backend change` is
the CLI form. The MCP server does not have the two methods yet: its `tools/list` snapshots would change, and that needs a
decision of the user.
