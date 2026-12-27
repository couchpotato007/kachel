# 0072: Popups

Date: 2026-12-21 · Status: proposed (decided by Claude, for review). Implements #118 (M5-11) of the motion and panels work
(#106). Builds on the element props of SPEC 10.1, the surfaces of ADR 0030, the keyboard of ADR 0071 and the positioner
rules of `xdg_positioner`.

## Context
A menu or a tooltip has to appear next to the element that shows it, sit on top of the bar, and go away when the user
clicks elsewhere or presses Escape. A popup is a surface of its own on the compositor, so it needs a parent, a position
and a size, and the headless backend must give the same positions as the compositor (ADR 0031).

## Decision

1. **The element and its enum props.** `Popup { placement, align, offset, on_dismiss, ... }` is a built-in element. `placement`
   is the prelude enum `Placement` (`Below`, `Above`, `Left`, `Right`; default `Below`), `align` the prelude enum `Align`
   (`Start`, `Center`, `End`; default `Center`), `offset` a length (default 0). Enum props use `PropTy::Enum` with
   `PropFill::Variant`, the default being a variant of the enum. `on_dismiss` is a handler (`PropTy::Handler`, optional);
   `on_hover`, `on_key`, `style`, `width` and `height` are the props of the other elements.

2. **Out of the parent's flow.** A popup takes no room in its parent: its node is laid out with zero bounds, and its
   content is not part of the parent's layout. The popup's children are its content, not a prop.

3. **The anchor.** The anchor of a popup is the painted rectangle of its nearest ancestor that is not a component. A
   `Button` has no children, so a popup next to a button is written inside a `Box` with it.

4. **The size: max-content.** The size of a popup is its content laid out at max-content (taffy, as a column). `width` and
   `height` win when set. The size is taken with the popup's own children only; nested popups are out of the flow.

5. **The positioner.** The placement is taken as given, then the constraint adjustment of `xdg_positioner` runs in
   `positioner.rs`: a flip on the main axis when the popup leaves the output there (the opposite placement, unless that
   leaves the output too), then a slide on the cross axis into the output (aligned to the start edge when the popup is
   larger than the output). The bounds are the output in the parent's coordinates. When the output size is not known, the
   bounds fall back to the parent's own rectangle.

6. **Surfaces and names.** Each open popup is a surface of its parent, named `popup-N` (counted from 1 per run, so the name
   is stable in a golden). The scene of a popup has `kind` `popup`, `parent` (the name of the parent surface) and `position`
   (the top left corner in the parent's coordinates); a bar has `kind` `bar`. A nested popup is parented to its outer popup.
   The popups of a popup are closed with it.

7. **Deviations of the part A implementation, kept for M5-11.**
   - The content of a popup steps its motion with the parent's motion; a popup has no motion of its own.
   - A popup does not reuse the previous layout: it is laid out in full on each frame it changes.
   - A changed popup (its position, size or grab changed) is closed and opened again, headless. Wayland repositions it in
     place in M5-12.
   - The popup surface has a transparent background; the look comes from the popup's own `style`.

8. **Grabs.** A popup grabs only when it has `on_dismiss`. A popup without it (a tooltip) never grabs and is never
   dismissed by a click. `PopupDesc.grab` records it and the scene shows `"grab": true|false` on each popup. Wayland uses it
   in M5-12.

9. **Outside clicks and Escape.** A `click`, or a `pointer` `down`, on a surface S dismisses every grabbing popup that is
   neither S nor an ancestor of S, the deepest first (a popup's children before it). Each `on_dismiss` runs once, as its own
   transaction: its writes are committed, a panic is reported and rolled back, and the other calls still run; the first
   error is returned. A press that dismissed at least one popup is consumed: no hover change, no press, no `on_click` and no
   focus change. Popups without a grab are never dismissed by a press. Escape: a `key` whose delivery finds no handler
   (`handled_by` null) and whose name is `Escape`, on a popup with `on_dismiss`, runs it. The bubble of a popup stops at its
   root, so it never continues into the parent surface.

10. **Replies.** `click` and `pointer` add `"dismissed": ["popup-N", ...]` in call order, and `key` adds
    `"dismissed": "popup-N"`, each only when something was dismissed. The existing replies do not change.

11. **Until M5-12.** On Wayland a popup is refused with W0014 and skipped, as a surface the compositor does not take. The
    headless backend shows the popups in full.

## Consequences
- The positions are the compositor's rules, written once, so a golden of a placement is a golden of the niri popup too
  (after M5-12).
- A popup is a surface, so a screenshot, a click and a key work on it with the inspector's methods unchanged.
- Grabs without a compositor grab are a model: the goldens check the order and the consumption, and M5-12 has to match
  them on niri.
- The deviations in 7 are kept small on purpose; each is a candidate for a later ticket, not for M5-11.

## Amendment (2026-12-21, M5-12, #119, decided by Claude, for review)
Status: proposed (decided by Claude, for review).
- Point 7: a changed popup is moved in place on Wayland (`xdg_popup.reposition`, ADR 0032 amendment), and headless still closes
  and opens it again. Point 11 is done: a popup is an `xdg_popup` on Wayland, and W0014 is only for a compositor without
  `xdg_wm_base`.
- Point 6: the inspector reports the position the compositor chose on Wayland (the configure's position), and the headless
  positioner's otherwise. The origin of a popup follows it.
- Point 5 is unchanged for the headless backend. On Wayland the same rules are the compositor's: the gap is grown into the anchor
  rectangle (ADR 0032 amendment), which keeps it on both sides of a flip.
- The change check of a popup leaves the anchor out: the requested x, y, placement, align, offset, grab and size decide. An anchor
  that moves the popup changes x or y and is applied; an anchor that moves without changing the position (the slide clamps it)
  changes nothing. This keeps the popups of the sample bar's golden unchanged; the anchor stays in the desc for the positioner.
- Point 9: a backend key of a surface with an open grabbing popup goes to that popup (ADR 0032 amendment).

## Amendment (#272): the keyboard of a popup that grabs

Decided by Claude, for review. niri keeps the keyboard focus where it is while an `xdg_popup` grab lasts, and it enters no
popup whose parent does not have the focus. So a menu on a bar got no keys at all, and one in a panel with
`keyboard = Exclusive` that opened together with it got none in about one opening of twelve.

- Before a popup that grabs opens on a layer surface, the Wayland backend brings the focus there: an exclusive panel gets it
  from the compositor anyway, and a bar gets the keyboard lent (`Exclusive`) until its last popup with a grab closes. A
  program does nothing for this, and a menu can hang on the button that opens it.
- The backend waits for the focus before the grab, at most 100 ms (niri gives it within about 10 ms). A compositor that
  gives none, or another surface that holds it, costs that time once, and the popup opens without keys.
- Other parents (`Never`, `OnDemand`, a background, a window, a popup) change nothing.
