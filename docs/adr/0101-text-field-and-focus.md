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
