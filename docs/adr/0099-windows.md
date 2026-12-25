# 0099: Ordinary windows, in the same process as the bar

Date: 2026-12-25 · Status: accepted (decided by the user in the M12 grilling session). The points under "Details" are proposed (decided by
Claude, for review).

## Context
A shell has bars, backgrounds, panels and popups, all of them placed by the shell itself. An editor or a picker is better as a window that
the user moves, resizes and closes like any other. The monitor editor of `examples/bar` is a panel only because there was nothing else.

SPEC 14 also asked for isolated parts: a part that crashes or hangs should not take the bar with it. The session first planned a process
per part, with several programs in a project, shared state between them and supervision. The user then dropped this for M12.

## Decision
1. **A window is an element**, `Window`, open while it is rendered, as `Panel` (ADR 0073). It shares state, props and closures with the rest.
2. **`on_close` decides.** Closing by the compositor is a request: the handler runs, and the window goes when the program no longer renders
   it. `on_close` is required, since a window without it could not be closed.
3. **`shell.window` in `main`** holds windows that belong to no bar. They stay when an output goes away.
4. **The compositor manages the window.** Kachel draws no title bar and offers no moving or resizing from the content.
5. **No modal dialogs** that belong to a parent window.
6. **Same process, same program thread.** A handler that never returns still stops all program code, and a crash of native code or of a
   graphics driver ends the whole shell. A panic is caught as before (SPEC 7).

## Details (proposed by Claude, for review)
- `Window` takes a title, an app id, a first size and a smallest size. Without a first size it is as large as its content. The compositor has
  the last word on the size, and the content is laid out in it.
- `shell.window` takes one element, whose tree has no surface of its own and renders `Window` elements by package state.
- On Wayland it is an `xdg_toplevel`. Decorations of the compositor are requested where it offers them.
- The keyboard focus comes from the compositor. Popups work in a window as in a bar. Escape does nothing by itself.
- A `Window` below a bar closes with the bar. An open window keeps its surface and its size across a hot reload.
- The scene has the kind `window`, with title, app id and size. Headless a window opens in its first size.
- The inspector can ask a window to close and can resize it, as the compositor does.

### Settled in #247 (proposed by Claude, for review)
- **Props:** `title`, `app_id`, `on_close`, and those of `Panel` that do not place it. Without `max_*`: only the compositor could keep
  to a largest size, and a tiling one does not. The default app id is `kachel`.
- **The size** is read once, when the window opens, and is at least the smallest size. In the window itself `width`, `height`,
  `min_width` and `min_height` play no part: the root fills the size the window has, also one that is smaller than the content.
- **A changed title, app id or smallest size** reaches the open window, which keeps its size and its popups.
- **A request to close** is asked again only after the program has answered the last one, so an impatient user does not run
  `on_close` twice in one busy moment. A leaving window is not asked.
- **No position** in the scene. Headless, a window counts as centred on its output, which matters only for popups at its edges.
- **The inspector** has one method `window` with `action` `close` or `resize`, also for `record`. `resize` is refused on a display
  (E0042).

### Settled in #248 (proposed by Claude, for review)
- **The size on a display:** where the compositor leaves it open, a window takes its own size: the first one, then the last one it had
  while it was neither tiled nor maximized. A size below the smallest one is followed too: sway's `resize` command gives such a size.
- **niri** gives a tiled window its column width and height, so `width` and `height` count only for a floating window, or with
  `default-column-width {}`. The guide shows the window rule. Not yet confirmed on niri by the user.
- **The decorations** are asked of the compositor. One that draws none leaves the window without; Kachel draws no title bar.
- **The scale** is the one the compositor wants for the window's own surface, not that of the output its bar is on, so a window that is
  moved to another output is drawn again at that output's scale.
- **A compositor without `xdg_wm_base`** shows no window: W0014, as for a popup.

### Settled in #249 (proposed by Claude, for review)
- **`shell.window(element)`** opens a *host*: the tree of the element, laid out but never shown. The backend does not know it. In the
  scene it is `host-N` with `kind` `host`, without size and frames, so that an agent sees the state that opens the windows.
- **Its windows have no output** (`output` is null) and start at scale 1 until the compositor names another scale. A popup outside a
  window, and a panel, are refused with W0014: there is nothing to place them on.
- **It counts as an open surface**, so the run goes on without a window and without an output, as the present rule says for a bar. In
  `shell.each_output` it closes with the output, as everything opened there.
- **Across a hot reload** a window is found again below the same bar or host by its app id and its place in the tree, then by the app id
  alone (an edit moved it), then by the place alone (an edit changed the app id). It keeps its surface, size, name and keyboard focus. The
  others are closed after the first frame of their bar or host, which says what the new program renders.
- **A window that is out of sight** takes no frame. The reload does not wait for it, so the inspector goes on answering.

### Measured in #257
Release builds of the end of M11 (c064b8ee) and of M12, in turn on the same machine (two cores, lavapipe, JIT), each with its own `examples/bar`.

| | M11 | M12 |
|---|---|---|
| Bar on sway at rest, windows closed, VmRSS (median of 3) | 98.9 MB | 100.2 MB; 99.0 MB with the bar of M11 |
| The same, CPU over 10 s | 0 to 0.3 % | 0 to 0.3 % |
| Reload after a line in `bar.kl` (medians of ten, two rounds) | 68, 70 ms | 78, 74 ms |
| Reload after a line in `theme.kl` | 71, 74 ms | 75, 76 ms |
| Reload after a new line at the top of `bar.kl` | 106, 108 ms (183 instances) | 126, 124 ms (232 instances) |

- The runtime costs nothing while no window is open. The 1.2 MB more belong to the larger program (the new picker and editor).
- An open picker (12 small pictures, headless) takes about 4 MB more and no CPU at rest. After it is closed the memory does not go back.
- A usual edit reloads below the goal of 100 ms. A line that moves the whole of `bar.kl` misses it, also with M11 on this day (94 ms in #244):
  every function is compiled again (ADR 0097). It grows with the example, not with the window.
- A headless reload was measured. The whole bar on the user's GPU was not.

## Alternatives
- **A thread per window:** helps against a handler that hangs, but reference counts are not atomic (ADR 0004), and a crash still ends all.
- **A process per window or part:** contains crashes too. It needs a second program, state shared as data, supervision, and a GPU connection
  for each process. Left open in SPEC 14, without a milestone.
- **Closing at once, with a notice to the program:** the monitor editor could not take back an unconfirmed change first.
- **Only `shell.window`, no element:** a component could not open a window from its own state (the reason for `Panel` in ADR 0073).

## Consequences
- The parts of a shell stay as dependent on each other as they are today.
- The monitor editor has to live in `main`: it must survive the changes of monitors that it makes itself.
