# 0073: Panels

Date: 2026-12-21 · Status: proposed (decided by Claude, for review). Implements #120 (M5-13) of the motion and panels work
(#106). Builds on the element props of SPEC 10.1, the surfaces of ADR 0030, the popups of ADR 0072 (a panel is a surface of
its own, like a popup) and the layer-shell client of ADR 0032.

## Context
A panel is a surface that stays at an edge or in a corner of its output while the rest of the shell changes: a calendar
under the clock, a launcher, a notification. The tracking issue first named it `shell.panel(config, element)` with an
`open: bool` binding. That shape cannot work: `state` exists only in component bodies, so an `open` value handed to a
function that `main` calls can never see a click in the bar. The calendar of #125 is opened by the clock, so the state that
opens it lives in the clock's component. A panel therefore has to be an element in a surface's tree, like `Popup`.

## Decision

1. **The element and its enum props.** `Panel { position, margin, keyboard, exclusive_zone, style, on_hover, on_key, width,
   height }` is a built-in element. A panel is open while it is rendered: `if open then Panel { ... } end` opens it and
   removing it closes it. It takes no room in its parent (its node has zero bounds, as a popup's), and its children are its
   content.

2. **The prelude enums.** `Position` has nine variants, the corners, the middles of the edges and the centre: `TopLeft`,
   `TopCenter`, `TopRight`, `MiddleLeft`, `Middle`, `MiddleRight`, `BottomLeft`, `BottomCenter`, `BottomRight`. Its default is
   `TopCenter`. The names avoid the variants of `Anchor` (`Top`, `Bottom`), of `Align` (`Start`, `Center`, `End`) and of
   `Option` (`None`). `Keyboard` has `Never`, `OnDemand` and `Exclusive`; `Never` stands for the layer-shell mode `none`,
   because `None` is a variant of `Option`. The default is `OnDemand`.

3. **Props.** `margin` (default `0px`) is the gap to the edges the panel sits on, and nothing on the other edges.
   `exclusive_zone` (default `0px`) is the space the panel reserves at its edge; it is none by default. `width` and `height`
   win when set; otherwise the size is the content at max-content, as for a popup. `on_hover`, `on_key`, `style` are the props
   of the other elements.

4. **Layer left out in M5.** The layer is not a prop: panels are on the top layer of layer-shell. A prop is added when a
   shell needs another layer.

5. **Placement, headless.** The panel sits in its output's rectangle (`positioner::place_panel`): on the left edge at
   `margin`, the middle column centred, the right edge at `width - margin`; top, middle and bottom the same way. It is
   placed in output coordinates, as its surface's `position` (the scene gives it as `position`).

6. **Placement, Wayland.** A panel is a layer-shell surface on its output, in the same list as the bars: anchors from the
   position (`TopLeft` = top and left, `TopCenter` = top, `Middle` = none, and so on), `set_margin` on the anchored edges only,
   `set_size` from the panel's size, `set_exclusive_zone` from `exclusive_zone`, and the keyboard interactivity of the mode.
   The compositor places it, so headless and niri agree by the same anchors and margins.

7. **Exclusive zone.** `exclusive_zone` is 0 by default, so a panel reserves no space and moves no window. A positive value
   reserves it at its anchored edge, as the bars do.

8. **Keyboard.** The modes are `Never` (no keyboard), `OnDemand` (the keyboard when clicked) and `Exclusive` (always while
   open). On Wayland the request is set on the layer surface here; the `wl_keyboard` that delivers keys is #116. Headless a key
   reaches a panel through the inspector's `key` method as for a bar (ADR 0071).

9. **Lifecycle.** A removed panel keeps its surface while its `exiting` style runs, as the other exiting nodes do; the
   surface closes when the node is gone. `starting` runs on opening. A panel's popups are its children's surfaces and close
   with it.

10. **Changes.** A changed panel (its position, size, margin, zone, or keyboard mode) is moved in place on Wayland: the
    backend trait gets `SurfaceBackend::resize(id, desc) -> bool`. Wayland applies the layer-shell requests and commits; the
    compositor's configure brings the size, and the panel is drawn again then. Its popups are closed with it and opened again
    at its new origin. Headless returns false, so the shell closes the panel and opens it again, as it does for a popup
    (ADR 0072). A bar is never resized: its output owns it.

11. **Names and scene.** Each open panel is a surface of its parent named `panel-N` (counted from 1 per run, so the name is
    stable in a golden). The scene of a panel has `kind` `panel`, `parent`, `output`, `position` (the top left corner on its
    output), `keyboard` and `exclusive_zone`.

12. **Ready before presenting.** A surface the backend is not ready to present (a layer surface before its first configure)
    is not presented: the shell damages its scope, and the next wake draws it. Headless is always ready once open, so its
    frames do not change.

13. **W0014.** A refused surface is a popup (the Wayland backend refuses popups until M5-12). Panels are no longer refused:
    the explain text names popups only.

## Deviations
- A panel has no layer prop in M5 (decision 4), and no per-panel motion of its own beyond its `starting` and `exiting`
  styles.
- Keys on a Wayland panel wait for #116; the keyboard modes are set but not yet used by the compositor's focus in a sway check.
- The sway test checks the placement and the zero reserved space; it does not check `Exclusive`, which needs the keyboard
  of #116.

## Consequences
- A panel is state-driven like any element: the clock opens the calendar with its own state, as the story requires.
- The placement rules are written once for headless and for layer-shell (decisions 5 and 6), so a golden of a headless
  placement describes the niri placement too, given the anchors.
- A panel is a surface, so a screenshot, a click and a key work on it with the inspector's methods unchanged.
- The sway test checks the top right placement, the zero reserved space and the unmapping on close with real pixels.
