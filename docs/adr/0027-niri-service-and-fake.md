# 0027: The niri service, zero-argument sources and the fake backend

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-19)

## Context
M2 ticket #26 is the first built-in service (SPEC 9.1, 9.4): `import "kachel/niri"` with sources for outputs, workspaces,
windows and the focused window, actions to focus a workspace or a window, and a fake backend driven by a JSON file, so
that `kachel render`, tests and agents can run a shell without niri. ADR 0008 puts built-in services in Rust, and the
service layer must take the real backend (#27) and later services in the same way.

## Decision
1. **Package.** `kachel/niri` is an embedded package like `std/...`: the loader resolves both prefixes, the same checks
   apply to its sources, and `kachel query symbols kachel/niri` works. Its file is `crates/kachel-std/kachel/niri/niri.kl`.
2. **Zero-argument sources.** A source with no arguments is written as a value (`niri.workspaces`). It is a `pub let`
   whose initializer calls a zero-argument intrinsic that is a source (`Native::is_source`, the `*_raw` functions with
   signature `fn() -> a`; the `let` annotation gives the type, since an intrinsic signature cannot name package records,
   as for `Async` in ADR 0026). Such a `let` is not set at start: each read of the global is a tracked read of the source
   (`Program::sources`, set by `lower`). The source is identified by its owner and its operation, and its cell is released
   with the owner, as the sources of `time.now` are (ADR 0025).
3. **Service state.** `kachel_ir::niri::Niri` keeps niri-ipc's `EventStreamState` (workspaces and windows) and the outputs
   by name. Every source is computed from that state: a list of records, sorted (outputs by name, workspaces by output,
   index and id with no output first, windows by id), or an `Option` for the focused window. An event of the stream is
   applied with niri-ipc's own `apply`, so the real backend and the fake share the code that changes the state.
4. **Backend.** `--fake niri=FILE` gives the fake. Without it the socket backend reads `$NIRI_SOCKET` (ADR 0029). Without
   that variable there is no backend: the sources are empty lists (and `None`), and the actions do nothing, with the
   warning W0002 printed once. The backend is a trait since #27 (ADR 0029), with the fake and the socket as its two
   implementations.
5. **Actions.** `niri.focus_workspace(id)` and `niri.focus_window(id)` are public intrinsics (`fn(int) -> ()`), not in a
   binding (E0510). The service records the action and returns the events niri reports for it: `WorkspaceActivated` for a
   known workspace, `WindowFocusChanged` for a known window. The loop delivers them at delay zero, so a source changes at
   the next turn of the loop, as it does with a real compositor. An unknown id is recorded and reports nothing.
6. **Fake file.** `{"outputs": {NAME: Output}, "workspaces": [Workspace], "windows": [Window], "events": [{"after_ms": N,
   "event": Event}]}` with niri-ipc's own JSON shapes and `deny_unknown_fields` (E0513 otherwise). Events are scheduled at
   start on the loop's clock, so they are virtual under `--fake time`. An event the fake cannot apply is dropped with W0003:
   one that names an unknown workspace or window (niri-ipc panics on those), keyboard layouts, and screencasts.
7. **`--fake-log FILE`** (`run` and `render`, needs `--fake niri`, else E0010) appends one JSON line per action, in niri's
   `Action` JSON, for example `{"FocusWorkspace":{"reference":{"Id":3}}}`. Every action is logged, including those that
   report nothing. Each answer of an activation token (ADR 0103) is logged too, as `{"ActivationToken":{"token":"..."}}`
   (`null` for none), in the order of the answers, next to the actions.
8. **`--advance MS`** (`render`). The clock ends at its start plus MS (the start of the `time` fake, or 0 without one), and
   the render runs the loop until nothing is pending before the snapshot. The tree is built first, so a scripted event
   updates the bindings through `Tree::settle`. `kachel run` has no `--advance`.
9. **Loop and tree.** The tree holds the runtime (`Tree::new(&mut runtime, program)`), so that it can run the loop. The
   loop keeps the signals its flushes change once a tree is attached (`Runtime::keep_changes`), and `Tree::settle` takes
   them: without this the changes of an event would be lost, since the loop flushes before the tree looks.
10. **Niri type mapping (niri-ipc 26.4.0).** `Output`: the logical fields `x`, `y`, `width`, `height`, `scale` come from
    `logical`; an output without a logical size is not listed. `Workspace`: `id` (u64) and `idx` (u8) are `int`. `Window`:
    `id`, `pid` (i32) and `workspace_id` are ids of `int`; `layout` and `focus_timestamp` are not exposed. The work order's
    field list matches niri-ipc except for `Output`, which has no flat logical fields. Ids are `int` (64-bit), so
    the `u64` of niri is `int` without loss below 2^63.
- An action with an id below zero sends nothing and prints W0005 (`invalid id N`); the id is never converted to a wrapped `u64`.

## Deviations
- The backend trait came with the socket backend, not with the fake (see 4 and ADR 0029).
- A scripted event for an unknown id is dropped with a warning, not an error: a run does not stop on an event the fake
  does not model.
- `--advance` without a `time` fake starts the clock at 0 (the epoch), so that the scene does not depend on the wall clock.

## Consequences
- A service is a Rust module with its state and a `NiriOp` table entry per source or action, plus a Kachel package
  whose `pub let`s name the sources. A source of a value that is not a list is an `Option`-valued `pub let` in the same way.
- The fake gives agents the whole data path: a scene with `--advance` shows scripted events, and `--fake-log` shows what
  the shell asked niri to do.
- `kachel run` does not collect the changes of its signals (9).
