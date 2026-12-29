# 0115: `kachel/clipboard`, a history in memory

Date: 2026-12-27 · Status: accepted (decided by the user in the M14 grilling session). The points under "Details" are proposed (decided by
Claude, for review).

## Decision
1. **Text and pictures** are recorded, in memory only: the history ends with the shell.
2. **Only a program that uses `kachel/clipboard` records.** Without it nothing is read.
3. **What a password manager marks as secret is never recorded.**
4. **Choosing an entry puts it on the clipboard.** The user pastes it. No key press is simulated.
5. **Limits, which a program can change:** 100 entries, 32 MB in total, 8 MB for one entry. The oldest go first; a text or picture that is already there moves
   to the top. Entries can be deleted one by one and all together. The previews of pictures count in the total too.
6. **The primary selection is not recorded.**
7. **On a real display the inspector shows an agent only the number, kind and size of the entries**, never their content. Headless it shows everything.

## Details (proposed by Claude, for review)
- The protocol is `ext-data-control-v1`, else `wlr-data-control-unstable-v1`; niri 26.04 has both. A compositor with neither gives a warning and an empty
  history.
- Secret is an offer with the type `x-kde-passwordManagerHint`. It is decided from the offered types, before any content is read.
- An offer with text is recorded as text, also when it has a picture; else PNG, JPEG or WebP. A picture is kept in the bytes it came in, and a small preview
  is made on a worker.
- An offer larger than the limit is stopped while it is read. An owner that does not send within 2 s is given up.
- The history outlives a hot reload, and what the shell itself puts on the clipboard is not recorded twice.
- The rule of point 7 also covers `tree`, `state.get`, `find`, `record`, the logs and screenshots by the inspector while entries are shown. How this is done for
  content that a program copies into its own state is settled in the ticket and recorded here; what cannot be covered is named in the guide.
- This is the last feature of M14, and the first one to leave it if the milestone grows too large.

## Settled in #292 (proposed by Claude, for review)
1. **"Uses the package" is a property of the program, not of a call:** a program into which an operation of `kachel/clipboard` is compiled records from its
   start. A history that began when its panel is first opened would miss everything before. After a hot reload to a program without it, the history ends.
2. **A program gets the first 1000 characters of a text** (`Entry.text`), its size in bytes, and of a picture its size in pixels and a preview (at most
   256 pixels a side). `put(id)` puts the whole content on the clipboard. There is no way to read the whole of a long text: nothing needs it yet, a listing
   of 32 MB would be copied with every change, and the inspector rule has less to cover.
3. **A thread of its own with its own Wayland connection** reads the offers and answers the pastes. It needs nothing of the surfaces, and a paste of a large
   picture does not hold up a frame. Previews are made one at a time on a second thread; the entry is listed before its preview is there.
4. **A new copy ends the reading of the one before.** The 2 s are without a byte arriving, not for the whole transfer. What is on the clipboard when the shell
   starts is recorded too. An empty text is not.
5. **The shell's own copy is recognised by an extra type** that it offers with a number of this process, so its content is not read back.
6. **`remove` and `clear` change the history only,** not what is on the clipboard at that moment.
7. **Limits return to their defaults at a hot reload,** but nothing is dropped until the next recording or `set_limits`, so a program that sets larger ones
   at its start loses nothing.
8. **The inspector finds content by comparing text,** because the language does not follow where a value came from. While the real clipboard is recorded, each
   text in an answer of the inspector is compared, without regard to case and white space, with the entries as the program sees them:
   - it is hidden when it has 4 or more characters and is part of an entry (an ellipsis at its end does not count), when it shares 12 characters in a row with an
     entry, when it contains a whole entry of 4 or more characters, or when it equals a shorter one. A hidden text is `<clipboard content>`.
   - Only the fields that Kachel fills from fixed words (such as the type of a node) are left out of the comparison.
   - `tree`, `state.get`, `record`, `logs` and every other answer go through this one place. `find` by `text` does not match a hidden text.
   - A line of the log that holds content is hidden for good before its entry leaves the history.
   - A screenshot, also one of `record`, is refused with E0050 while its surface has a hidden text or shows a preview of an entry.
   - The answer of `call` is not changed: there the program itself decided to give something out.
   - Too much can be hidden (a label "Close" while an entry contains that word). That is the safe side.
   This protects against content that ends up in an agent's context by accident. It is no wall against a program on the same machine that wants the clipboard: that
   one can run `wl-paste`.
9. **Not covered, and named in the guide:** content that the program changed (split into single words under 4 characters, turned into a number, encoded), content it
   still holds after the entry has left the history, content drawn by a shader or a picture it made itself, and what it prints to its own standard output or to a file.
10. **The inspector gets `clipboard.history`:** number, kind and size of the entries, and headless their content.

### Built (#292)
- `clipboard/wayland.rs` is the thread, `choice.rs` the decision by the offered types, `pipe.rs` the transfers, `hide.rs` the comparison. Without a protocol the run warns
  with W0028, again after each hot reload, as each run tries again.
- Only the keys below `state` and `derived` are compared, as those of a map are the program's. All other keys are Kachel's field names: a copied text with the word
  `children` must not break the tree.
- `record` with pictures checks every frame it takes, as an entry can appear while it records.
- The log is also hidden when a reload ends the use of the package and drops the entries.
- A copy made in the moment in which a hot reload changes over can be missing from the history: its report was on the way to the old run. The clipboard itself is not touched.
  Reading the selection again after each reload would close this, but would bring back an entry that was just deleted.
- Tested in the nested niri, mostly over `ext-data-control-v1`, which niri offers and the shell prefers, and also over the wlr protocol.

### Built (#293)
- The panel is `examples/bar/clip.kl`, opened by `kachel call clipboard toggle`; it is the only reader of `clipboard.entries()`, and it is mounted only while open.
- Point 4, the order and the search: newest first, always. The query is split at white space and case folded; an entry matches when every word occurs in
  its text (no fuzzy ranking). A picture matches by the words of `picture WIDTHxHEIGHT`. The searched text is the 1000 characters of `entries()`.
- Point 6, the choice: kept by the entry's id, so a copy that arrives while the panel is open does not move it. The panel opens on the first row, and a
  change of the query chooses the first row again.
- Point 7, the keys: Ctrl+D deletes the chosen entry and the choice goes to the row that takes its place (the last one at the end). Ctrl+Shift+D asks, and Enter
  deletes all; any other key takes the question back. The pointer has an `x` on the chosen or the hovered row and a `Delete all` in the footer, which asks by a
  second click. The field takes Delete itself, so Ctrl+D is the key.
- What the example had to work around in the language or the UI:
  - **`on_key` does not tell a repeat from a press.** A held Ctrl+Shift+D would answer its own question, so Enter answers it, and Ctrl+Shift+D again only asks.
    A pressed modifier is a key of its own as well (`Control_L`), so a second press of the same chord would have taken the question back first.
  - A derived value follows a write to its source at once, also inside a handler: the entry to delete is read into a local before the choice moves.
  - **A component parameter cannot be annotated** (`component X({entry: T})` is a parse error), and an untyped parameter takes its type from the first use.
    `Image(bytes)` on `entry.preview` made the field `Option[string]`, which then failed with E0301 at the call site. A typed helper
    (`fn clip_preview(e: clipboard.Entry): Option[Bytes]`) carries the type.
  - **A golden step cannot type a space.** The steps split their line at white space, so a two-word query cannot be typed in a case. The two-word rule is a
    `test` in `clip.kl`; the golden case searches a picture and a single word.
  - **The fake clock moves to the next timer, not only by `clock.advance`.** The bar's start-up animations run the fake clock past 300 ms, so a copy that is due
    at 300 ms arrives before the test opens the view. The case's copies are due at 3000 ms and 5000 ms.
  - The text of a long first line is cut at 80 characters with an ellipsis; the number of lines counts the lines that are not blank.
- Closed, the panel costs nothing: the frame count of the bar is the same before and after a copy.
- The nested niri test `a_clipboard_history_puts_the_older_copy_back_on_the_nested_niri` copies two texts, opens by a key of niri, chooses the older one and
  puts it back; `wl_copy` and `wl_paste` moved to `tests/common/nested.rs`.

## Alternatives
- **A file on disk:** survives a restart, but leaves private text there.
- **Refuse `tree` and `state.get` as a whole while the history is not empty:** covers everything, but then no agent can inspect a shell with a clipboard history.
- **Mark values that come from the clipboard, and follow the mark through the program:** exact, but a cost for every text operation of the language.
