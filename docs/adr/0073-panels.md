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
   *Changed in #181 (2026-12-23, decided by Claude, for review):* the rectangle is the output's free area, not the whole
   output: the bars of the output take their height at their edge, and a panel with a positive `exclusive_zone` at
   `TopCenter`, `BottomCenter`, `MiddleLeft` or `MiddleRight` takes that zone at its edge, as layer-shell defines it. The
   panel being placed does not count its own zone; corner places and `Middle` reserve nothing. A bar is placed as before,
   and a popup still uses the whole output.

6. **Placement, Wayland.** A panel is a layer-shell surface on its output, in the same list as the bars: anchors from the
   position (`TopLeft` = top and left, `TopCenter` = top, `Middle` = none, and so on), `set_margin` on the anchored edges only,
   `set_size` from the panel's size, `set_exclusive_zone` from `exclusive_zone`, and the keyboard interactivity of the mode.
   The compositor places it, so headless and niri agree by the same anchors and margins.
   *Changed in #181 (2026-12-23, decided by Claude, for review):* headless now places a panel in the same free area as
   point 5 describes, which is where the compositor puts a layer surface with exclusive zone 0 beside the bars. The sway
   test already asserted this (the panel 8 px below the bar), so headless and sway agree now.

7. **Exclusive zone.** `exclusive_zone` is 0 by default, so a panel reserves no space and moves no window. A positive value
   reserves it at its anchored edge, as the bars do.
   *Added in #429 (2027-01-02, decided by Claude, for review):* a negative value reserves nothing and ignores the zones of the
   others, as the -1 of layer-shell does: the panel is placed in the whole output instead of its free area, headless too. It
   is for a panel that belongs to a bar and must stay there while another panel of the shell reserves room at an edge.

8. **Keyboard.** The modes are `Never` (no keyboard), `OnDemand` (the keyboard when clicked) and `Exclusive` (always while
   open). On Wayland the request is set on the layer surface here; the `wl_keyboard` that delivers keys is #116. Headless a key
   reaches a panel through the inspector's `key` method as for a bar (ADR 0071).

9. **Lifecycle.** A removed panel keeps its surface while its `exiting` style runs, as the other exiting nodes do; the
   surface closes when the node is gone. `starting` runs on opening. A panel's popups are its children's surfaces and close
   with it.

10. **Changes.** A changed panel (its position, size, margin, zone, or keyboard mode) is moved in place on Wayland: the
    backend trait gets `SurfaceBackend::resize(id, desc) -> bool`. Wayland applies the layer-shell requests and commits; the
    compositor's configure brings the size, and the panel is drawn again then. Its popups are closed with it and opened again
    at its new origin. Headless returned false, so the shell closed the panel and opened it again, as it does for a popup
    (ADR 0072). A bar is never resized: its output owns it.
    *Changed in #269 (2026-12-27, decided by Claude, for review):* headless moves a panel in place too, so its name, hover and
    drag stay as on Wayland. A popup is still opened again, as before.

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

## Amendment (2026-12-22, M5-18, #125, decided by Claude, for review)

The panel takes the prop `on_dismiss` (`fn()`), the same as a popup's (ADR 0072, point 9). It runs once per cause, as its
own transaction, when a panel that has it is dismissed:

1. a press or a `click` on another surface of the shell, that is not the panel nor one of its popups: the press is
   consumed, as a press outside a popup is (`dismissed` in the reply);
2. an `Escape` that no `on_key` of the panel handled;
3. the keyboard focus leaves the panel for a surface that is neither the panel nor one of its descendants.

A panel that is leaving (its root is `exiting`) is never dismissed and never consumes a press. A panel without `on_dismiss`
behaves as before.

Why the focus and not a grab or a full-screen catcher: a layer surface gets no event for a click elsewhere, but niri gives
an `OnDemand` layer surface the keyboard focus when it is mapped and takes it away when anything else is clicked. The
backend reports the keyboard enter and leave as `BackendEvent::Focus`; the shell applies the last focus event of a batch
after the other events, so a press on the bar in the same batch dismisses the panel before the focus is looked at. A
full-screen catcher would take the pointer from the whole output and is not a layer-shell feature; a grab is only a popup's
(ADR 0072 point 9).

Limits, which the calendar of the sample bar lives with:

- `Exclusive` keeps the keyboard focus on niri, so no focus change is seen: only Escape and a press on the shell's own
  surfaces dismiss it.
- `Never` has no keyboard focus and no Escape: it is dismissed by a press on the shell's own surfaces only.
- On sway an `OnDemand` panel has no focus until it is clicked, so a focus loss before the first click does nothing.
- Anything that takes the focus closes the panel too, for example a workspace switch by key.

Motion: a popup or a panel runs its own motion, with its own pointer and focus. Before #125 the motion of the parent surface
wrote the shown values into the child's tree, and the child's layout folded the styles again over them, so `starting`,
`exiting` and transitions were listed in `animations` but never painted on a popup or a panel. Now the parent's motion visits
only the root of a child, so that it can leave as a ghost; the child's content is stepped by the child's motion before its
size is taken. A leaving child keeps the content it showed last. Golden: `inspect/panel_motion`.

The surface of a panel cuts off what is painted outside it, such as a shadow or a slide. A panel that has either puts its
card in a panel with a clear padding (the calendar of the sample bar). A press on that padding is a press on the panel and
does not dismiss it.

