# 0101: `TextField` and the focus by Tab

Date: 2026-12-25 · Status: accepted (decided by the user in the M12 grilling session: one line, the text belongs to the program, Tab reaches
everything that can be clicked). The points under "Details" are proposed (decided by Claude, for review). Extends ADR 0071.

## Context
Keys reach elements through `on_key`, and a click sets the focus (ADR 0071). There is no text input, no Tab, no key repeat and no clipboard.
A search field, settings and the launcher of M13 need them.

## Decision
1. **`TextField` has one line.** It has a cursor, a selection by mouse and keyboard, copy, cut and paste, a placeholder and dead keys.
2. **The text belongs to the program:** `text` goes in, a change comes out through `on_change`.
3. **Tab reaches** text fields and every element with `on_click`, in the order of the tree, in windows and in panels with a keyboard. Enter
   and Space click. A property takes an element out.
4. **A modifier `focused`** gives the look.
5. **Not in M12:** several lines, input methods (IME), drag and drop.

## Details (proposed by Claude, for review)
- When the program sets another text than the one just reported, the field shows the program's text. So a program can limit an input.
- Fast typing while a handler is busy loses nothing: each edit applies to the text that the field had after the one before.
- Cursor and selection move by grapheme clusters, and by words with Ctrl. Home, End and Ctrl+A work.
- Enter calls `on_submit`. Keys that the field does not use bubble as in ADR 0071, so Escape and the arrows up and down reach the program.
- Shift+Tab goes back. At the end the focus starts over. A Tab that an `on_key` handled moves nothing.
- `focused` is shown for a text field always, for other elements only after the keyboard was used.
- A field can ask for the focus when it appears, for a search field in a window that opens.
- Keys repeat at the compositor's rate on Wayland; the repeat also reaches `on_key`.
- Copy and paste use the Wayland clipboard, text only. Headless the clipboard is a value of the run that the inspector reads and sets.
- The inspector types a text into the focused field. The scene shows text, cursor, selection and focus.

## Alternatives
- A field that owns its text, which the program asks for: less code for one field, but a second kind of state beside `state`.
- Focus only by an explicit property: safe, but every program would forget it somewhere.

### Settled in #251 (proposed by Claude, for review)
1. `focusable` (bool) is a prop of every built-in element. Default: an element with `on_click` is focusable. `false` takes it out,
   `true` puts an element without `on_click` in. It is not allowed in a modifier block.
2. The order is the pre-order of the shown tree of one surface; Tab and Shift+Tab (`ISO_Left_Tab`) go to the next and the previous
   stop and wrap. Without a focus, Tab gives the first stop and Shift+Tab the last. Ctrl, Alt or Super with Tab is no focus key.
3. A key bubbles through `on_key` first, as in ADR 0071. Only when no handler takes it: Tab moves the focus, and Enter, KP_Enter or
   Space without Ctrl, Alt or Super clicks the focused element when it is focusable and has `on_click`. Escape dismisses as before.
   Enter and Space show the focus.
4. When an `on_key` is in the way of a Tab, the Tab waits for the program's answer, and further keys of that surface wait behind it,
   in order. A handler that takes the Tab keeps the focus. A handler that panics keeps the focus too. The waiting keys are dropped
   when the surface closes and at a hot reload.
5. A click focuses the nearest ancestor-or-self that has `on_key` or is focusable.
6. The block `focused` holds while the node has the focus and the focus is shown. Blocks apply in the order hover, focused,
   pressed, starting, exiting; later wins. The focus is shown after Tab, Enter or Space, and hidden by a pointer press.
7. The focus is lost for good when its node leaves the shown tree or starts to exit. A new node with the same identity does not get it.
8. A key that the keyboard repeats is repeated by Kachel's own timer in `kachel-wayland` (`repeat.rs`), at the compositor's rate after
   its delay, and it stops on release, on focus loss and when the keyboard goes. A repeat reaches `on_key` and moves Tab, but neither
   clicks nor dismisses. Repeats are dropped while the program has not answered an earlier repeat or a Tab; a press is never dropped.
