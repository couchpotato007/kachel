# 0030: Shell surfaces, the frame model and the headless backend

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-19)
Amended by ADR 0032: the Wayland backend is the surface backend of a run on a display; W0008 is retired (E0016 instead).

## Context
M2 ticket #28 makes a shell a project (SPEC 10.6): `shell.bar` opens a bar on an output, one bar per output comes from
`niri.outputs`, and the frame model of SPEC 10.4 renders only the surfaces with damage. The rendering path of `kachel
render` (ADR 0022) and the reactive tree (ADR 0024) already exist; what is new is the surface, the backend that presents
it, and the loop that decides when to render. Wayland (layer-shell) is ticket #30, so this ADR fixes the seam it plugs into.

## Decision
1. **Anchor.** `Anchor = Top | Bottom` is a prelude enum (like `Align`). Left and Right come with vertical bars. An
   intrinsic signature cannot name an enum (sema), so `kachel/shell` passes the anchor to the native side as its tag
   (Top 0, Bottom 1) with the Kachel function `anchor_tag`.
2. **Actions.** `shell.bar(opts: shell.Options, root: Element)` and `shell.each_output(f: fn(niri.Output) -> ())` are
   actions: E0510 in a binding or `derived` value. `bar` checks that the output is listed by niri, and gives W0007
   otherwise. A run with no surface backend gives W0008 (the bar is not opened).
3. **Queue, not build.** The interpreter does not build trees: `shell.bar` queues a `SurfaceRequest` (id, output,
   logical width and scale of the output, height, anchor, and the root element) in the runtime. The UI (`kachel-ui`
   `Shell`) takes the events of `Runtime::take_surface_events` and builds each surface's tree in a scope of its own.
   A surface is therefore one scope with the root element's signals, and closing it releases them.
4. **each_output.** A watcher holds the callback. Each output that appears calls it once, as a handler, with the surfaces
   it opens in that call grouped under the output. When the output disappears its surfaces close and the output is
   forgotten, so it is called again if it comes back. The check runs when the watcher is added and when niri's outputs
   answer (the socket asks for them after each workspace change).
5. **Liveness.** An open surface keeps the loop waiting, as a connected niri does: a real-clock run does not end while a
   surface is open. Under a fake clock the run ends at `until`, as before (ADR 0025).
6. **Frame model (SPEC 10.4).** `Shell::run` repeats: apply the surface events (add or remove trees), settle the trees
   (flush the signals, apply changed bindings), render each surface with damage (layout, paint, present), then one
   loop step (wait, handle the events, flush). A change of a binding damages the surface of its owner's scope; a new
   surface is damaged when it is added. A surface without damage is not laid out or painted.
7. **Backend trait.** `SurfaceBackend` has `open(desc) -> SurfaceId`, `close(id)` and `present(id, pixmap)`. `SurfaceDesc`
   is the output, the anchor, the logical width and height, and the scale. `Headless` counts the frames it is given. The
   Wayland backend (#30) implements the same trait.
8. **Headless run.** `kachel run --headless` uses `Headless`. Without `--fake niri` and without `$NIRI_SOCKET` the niri
   of the run has one output, `HEADLESS-1`, 1920 by 1080 at scale 1. `--snapshot DIR` needs `--headless` (E0010).
9. **Snapshot format.** For each open surface: `DIR/bar-OUTPUT.png`, the frame at its physical size (logical times scale),
   and `DIR/bar-OUTPUT.json`, the scene of `kachel render` (ADR 0022) with `"frames"` added. Panics of callbacks and of
   components are reported as for `kachel run` (exit code 101). The background is opaque black.
- `shell.bar` with a height below 1px opens no bar and prints W0009; `kachel render --size` with a zero dimension is E0010.
- A surface whose root is an element (`Row { Bar {} }`) gives its instances their paths as well (the instances below the root).

## Deviations
- The exclusive zone of a bar (its height) is carried in the request but nothing reserves it yet; headless has no
  compositor to reserve it in.
- A change of an output's size is not followed: the surface keeps the size it was opened with.
- `shell.bar` checks its output when it is called. With the socket backend the outputs may not have arrived yet at that
  point (they are requested at start), so an early `shell.bar` on a real output can give W0007. `each_output` is not
  affected, since it runs when the outputs arrive.
- Two surfaces on one output write the same snapshot file names, so the second overwrites the first.

## Consequences
- The frame counter of a surface is the number of frames its backend was given; the tests use it to show the damage
  rule (`crates/kachel-ui/tests/shell_surfaces.rs`).
- New codes: W0007 (no such output for `shell.bar`) and W0008 (no surface backend). Each has a golden test.
- The tree now has surface scopes beside the render root: a scope knows its surface, and the paths of all roots are
  computed together. `kachel render` is unchanged; its goldens did not move.
