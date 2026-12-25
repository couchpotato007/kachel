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

### Settled in #254 (proposed by Claude, for review)
1. Props: `text` and `on_change` are required. Then `on_submit`, `placeholder`, `autofocus`, `placeholder_color`
   (default: the colour at 50 % alpha), `cursor_color` (default: the colour), the props of `Text` except `on_click` and
   `on_drag`, and the box props. A field has no children. Its two colours glide and stand in blocks, as `bar_color` does
   (#253).
2. Size: one line of its font plus its padding. Width 200 px when nothing else gives one; never by its text.
3. The text is cut to the content box and shifted by an own offset, the least way that keeps the cursor visible. The
   cursor is a 1 px line of the height of the line. It does not blink, and it shows only while the field has the focus.
4. The cursor and the offset are state of the render side, kept by node identity (also across a hot reload). The text is
   the program's.
5. An edit is applied on the render side, shown at once, and `on_change` gets the whole new text. The surface's further
   keys wait for the answer (point 4 of "Settled in #251"). With the answer the field shows the program's text. The
   cursor stays where the edit put it when the program took the text as it is. When it set another one that still ends
   with what stood behind the cursor, the cursor stands before that; else it keeps its place, limited to the text and on
   a cluster boundary. A panic in the handler counts as an answer. An edit that changes
   nothing calls nothing. A program that sets another text without an edit gets the same cursor rule, and `on_change` is
   not called.
6. Keys the field takes before any `on_key`, its own too: a text without control characters and without Ctrl, Alt or
   Super (Space too: it does not click); BackSpace and Delete (a cluster; with Ctrl a word); Left and Right (a cluster;
   with Ctrl a word); Home and End, and their KP_ variants; Return and KP_Enter when there is an `on_submit`. These are
   taken also when nothing can move. All others bubble as in ADR 0071: Tab, Escape, Up, Down, Page Up and Down, Enter
   without `on_submit`, everything with Alt or Super, and unknown Ctrl keys. Shift with an arrow moves as without Shift
   (until #255).
7. Words are found with `unicode-segmentation`. Left goes to the start of the word before, Right to the end of the word
   after.
8. Focus: a field is always a stop of Tab unless `focusable = false`. A click focuses it either way and puts the cursor
   at the nearest cluster boundary. `focused` holds for it whenever it has the focus. Tab into it puts the cursor at the
   end. `autofocus`: a node that is new on the shown tree takes the focus, cursor at the end; of several new ones, the
   first in tree order.
9. Scene: `field: {text, placeholder, cursor, offset}`, with `cursor` counted in clusters.
10. Right-to-left text is painted as `Text` paints it. The cursor in it is not promised. A line break in `text` is shown
    as `Text` shows it.
- A press on a field focuses it at the press and places the cursor. It never clicks or drags an ancestor.
- A press while an edit is pending places the cursor at once, and the waiting keys go in there.
- A field has no `on_click` and no `on_drag`. Repeats are dropped while an answer is pending; presses are not.
- `autofocus`: only a node that is new counts. A hot reload that keeps the node does not count. One that comes back
  while it was leaving counts as new.
- Inspector `type`: one key press per grapheme cluster, each answered before the next. It refuses control characters,
  and it is refused when the focus of the surface is no field. It stops when the focus leaves the field.
- Dead keys are composed by smithay-client-toolkit (xkb compose). The compose table depends on the locale of the
  process.
- A field in a bar gets no keys on Wayland, because a bar has no keyboard focus.
