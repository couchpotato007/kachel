# 0101: `TextField` and the focus by Tab

Date: 2026-12-25 · Status: accepted (decided by the user in the M12 grilling session: one line, the text belongs to the program, Tab reaches
everything that can be clicked). The points under "Details" are proposed (decided by Claude, for review). Extends ADR 0071.

## Context
Keys reach elements through `on_key`, and a click sets the focus (ADR 0071). There is no text input, no Tab, no key repeat and no clipboard.
A search field, settings and the launcher of M14 need them.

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
   stop and wrap. Without a focus, Tab gives the first stop and Shift+Tab the last. **Changed in #270 (decided by Claude, for review):** when
   the focused node left the tree, Tab goes on from its place: to the first stop there or after it, Shift+Tab to the last one before it.
   A press forgets the place. Deleting entries of a list by key otherwise started at the top of the panel after each one. Ctrl, Alt or Super with Tab is no focus key.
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
2. Size: one line of its font plus its padding. Width 200 px when nothing else gives one (`align_self = Stretch` in a column does, #256); never by its text.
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
   Amendment (#260): the text of the answer is the one of the newest tree of the surface's host, the open surface of the
   same bar that is no child (its bar or its host window), also for a window, panel or popup; a field that the host's
   tree does not hold takes the text of the surface's own newest tree.
6. Keys the field takes before any `on_key`, its own too: a text without control characters and without Ctrl, Alt or
   Super (Space too: it does not click); BackSpace and Delete (a cluster; with Ctrl a word); Left and Right (a cluster;
   with Ctrl a word); Home and End, and their KP_ variants; Return and KP_Enter when there is an `on_submit`. These are
   taken also when nothing can move. All others bubble as in ADR 0071: Tab, Escape, Up, Down, Page Up and Down, Enter
   without `on_submit`, everything with Alt or Super, and unknown Ctrl keys. Shift with an arrow selects (see "Settled
   in #255", point 2).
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

### Settled in #255 (proposed by Claude, for review)
1. **The anchor.** `Field` gets `anchor`, the other end of the selection: a byte place on a cluster boundary. The
   selection is what lies between the anchor and the cursor; equal means no selection. The render side owns it as it
   owns the cursor, keeps it by identity, also across a hot reload. The program cannot read or set it.
2. **Shift and the cursor keys.** Shift with Left, Right, Home or End (also with Ctrl, and the KP_ variants) moves the
   cursor and keeps the anchor. Ctrl+Home and Ctrl+End still bubble. Without Shift the anchor goes with the cursor.
   Left and Right without Ctrl, with a selection, go to its start or its end and move no further; with Ctrl they move
   from the cursor. Ctrl+A selects the whole text: the anchor at the start, the cursor at the end.
3. **Edits over a selection.** Typing, a paste, BackSpace and Delete (with Ctrl too) replace or remove the selection
   when there is one, and nothing else. Afterwards the anchor is at the cursor.
4. **The program's text.** A text the program sends that equals the shown one keeps the selection. Another text ends
   it: the anchor goes to the cursor, which follows the rule of "Settled in #254", point 5.
5. **The mouse.** A press places the cursor and the anchor. A move with the button held moves the cursor to the
   nearest cluster boundary and keeps the anchor. The cursor may leave the box: the place is limited to the text, and
   the text shifts so that the cursor stays visible. A release, a press or a leave ends the drag. The hover rests from
   the press to the release, as the thumb of a `Scroll` does (#253). A field that goes away or starts to exit ends it.
6. **Double click.** A second press on the same field within 400 ms of the first, and at most 5 px away, selects the
   word boundary segment under the pointer. The time is the render side's clock, so a fake clock counts. A press on a
   space selects the space. A third press starts again as a first one. The inspector's `click` is never a double
   click; two `pointer action=down` calls are. After a double click, a drag moves the cursor to the nearest cluster
   boundary and keeps the anchor.
7. **Look.** `selection_color` is a colour; its default is the shown `color` at 30 % of its alpha. It glides and
   stands in blocks, as `cursor_color` does. It is painted behind the text, as high as the cursor and cut to the
   content box, and only while the field has the focus. The cursor stays visible at its end. The selection itself stays
   when the focus goes.
8. **Scene.** `field.selection` is null, or `{start, end}` in clusters with start < end. The reply of `type` is
   unchanged.
9. **Keys the field always takes.** Ctrl+A, Ctrl+C, Ctrl+X and Ctrl+V, without Shift, Alt or Super, are taken before
   any `on_key`, also when nothing is selected. The key name is `a` or `A` (Caps Lock), and so on. Ctrl+C and Ctrl+X
   without a selection leave the clipboard as it is. A repeat of Ctrl+C or Ctrl+X does nothing; a repeat of Ctrl+V
   pastes again.
10. **The clipboard belongs to the backend.** `SurfaceBackend::copy(text)` and `SurfaceBackend::paste()` are its
    calls. `paste` answers `Paste::Now(Option<String>)`, or `Paste::Later(number)`; then the backend reports
    `BackendEvent::Pasted { number, text }` later. While a paste is on its way, the further keys of that surface wait
    in order behind it; the other surfaces go on. The text goes in at the cursor of the field that asked, if it still
    has the focus; otherwise it is dropped.
11. **One line, one edit.** A pasted text becomes one line: `\r\n`, `\n`, `\r` and tab each become a space, and
    line breaks at the end are dropped. Other control characters are dropped. An empty result does nothing. A paste
    is one edit, so one `on_change`. It ends after 10,000 characters (grapheme clusters, #257): each key shapes the whole
    line, measured at about 3 ms for 1,000 characters, so 1 MiB pasted by mistake would stop the shell for seconds. A
    text that the program sets is not cut.
12. **Wayland.** The clipboard goes through `wl_data_device` (smithay-client-toolkit). A paste takes the first of
    `text/plain;charset=utf-8`, `UTF8_STRING` and `text/plain` that the selection offers. A copy offers these three
    and also `STRING` and `TEXT`. There is no primary selection. The pipes are non-blocking and an epoll watches them,
    so reads and writes never block the render thread. A read ends after 1 s from its start, at more than 1 MiB, or at
    an error, and then nothing is pasted; text that is not UTF-8 is nothing too. A write ends at the reader's close or
    after 1 s without progress. Our own copy is pasted from memory, not through the compositor, until the compositor
    cancels our source.
13. **Headless and the inspector.** Headless, the clipboard is a value of the run: empty at its start and kept across
    a hot reload. `clipboard.get` answers `{"text": string or null}`. `clipboard.set {text}` answers `{"set": true}`;
    the text may be empty. On a display both are refused with E0043, because the clipboard there belongs to the user.
    The MCP server has the tools `clipboard_get` and `clipboard_set`.
