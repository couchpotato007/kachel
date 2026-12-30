# 0120: A bar can change its edge

Date: 2026-12-30 · Status: proposed (decided by Claude, for review). Built with #306 (slice 1). Extends ADR 0030 (surfaces),
ADR 0034 (hot reload reuses surfaces by output and anchor) and ADR 0073 (panels are placed in the free area of their output).

## Context
`shell.bar` fixes the anchor of a bar when it opens. A second call opens a second bar on the same output. So a program cannot
move a bar: the sample bar that the user wants at the bottom has no way to get there after it opened at the top. The
settings of the sample bar (#306) need it.

## Decision
1. **`shell.move_bar({output, from, to})`** is an action of `kachel/shell`, public, with `from` and `to` of the prelude enum
   `Anchor` (Top or Bottom). It moves the bars of `output` that are anchored to `from` to `to`, in place. Native:
   `move_bar_raw(output, from, to)` with the tags of `anchor_tag`.
2. **In place.** A moved bar keeps its surface, its surface name (`bar-DP-1`), its tree, its state, its hover and its open
   popups and panels. Nothing is closed and opened again. Its free area changes with the edge, so its panels and popups are
   placed again in the same frame (the bar is drawn again as moving, as a changed panel position is, #269).
3. **Which bars.** All bars of the output at `from`. No such bar, or `from` equal to `to`: nothing happens, and no warning. An
   output that niri does not list: W0007, as for `shell.bar`. Inside a binding or `derived` value: E0510, as for `shell.bar`.
4. **Wayland.** The layer surface gets `set_anchor` with the edges a bar of that edge gets when it opens; then a commit. The
   size and the exclusive zone stay. A bar that is not configured yet is moved the same way; its first configure comes later.
5. **The description.** After the move the bar's own description has the new anchor. A hot reload reuses surfaces by output
   and anchor (ADR 0034), so the bar is found at its new edge.
6. **The backend says whether it moved.** `SurfaceBackend::move_bar` is false by default; a backend that cannot move a bar in
   place leaves it where it is. Headless and Wayland move it.

## Rejected
- **`each_output` runs again by itself** when the anchor changes. It would open and close the bars of every output on a
  settings change, and it has no way to say which bar moves.
- **An anchor read as a binding.** A bar whose anchor is read from a state would be opened again by the runtime on each change;
  the program would have to watch its own state for it. An action states the change once.
- **Closing and opening the bar.** It loses the state of the bar (its `state`s, its hover, its scroll position) and its
  popups; the user would see the bar flash.
