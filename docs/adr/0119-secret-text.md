# 0119: Secret text in a `TextField`

Date: 2026-12-30 · Status: proposed (decided by Claude, for review). Built (#302). Extends ADR 0101 (text fields) and ADR 0115
(the clipboard guard of the inspector).

## Context
A password field of the shell must not show its text on the screen. The inspector answers every call with JSON, PNGs and logs
that an agent reads. Those answers must not carry the text either. The clipboard already has such a guard (ADR 0115, point 8):
the texts of the real clipboard are replaced in the answers. A secret text needs the same guard, with its own marker.

## Decision
1. **`secret: bool` is a prop of `TextField`**, optional, default false. It is not allowed in a modifier block (E0334), and a
   non-bool value is E0301.
2. **The screen shows one dot (U+2022) for each grapheme cluster** of a secret text. The caret and the selection are placed
   among the dots. A word move (Ctrl+Left, Ctrl+Right, a double click) covers the whole text, since the text has no words to
   the eye. Ctrl+C and Ctrl+X do nothing in a secret field. Paste still works.
3. **The inspector replaces a secret text by `<secret text>`** in every answer but that of `call`: the tree, the errors, the logs, the answers of
   `key`, `click` and `type`, `find`, `clipboard.get`, `state.get`, the snapshots of every surface and the recording. The text
   is taken from the `text` prop of the node and from the field state. The secret marker wins over the clipboard marker
   `<clipboard content>` when a text is both.
4. **The last text is kept only while the field is there.** Each successful collection of the shell replaces the list of
   secret texts. When the shell cannot read the tree to collect them, it uses the list of the last successful collection. No program reaches
   that case today; the fallback keeps the guard whole if one does. Reason:
   no copy of a password lives longer than the program keeps it. A field that the program removes stops hiding its text at the
   next successful collection.
5. **`find` never matches a text that the guard hides.** A secret field still matches by its type, its id and its dots. A
   search for part of the secret finds no node.
6. **The guard reuses the clipboard rule** (`kachel-ir` clipboard/hide.rs): a text is hidden when it has 4 or more characters
   of a secret, or 12 characters in a row that a secret shares. Case and white space are folded.
7. **A picture is exempt.** A `png` in an answer is base64 text, and a secret can occur in it by chance. Pictures with clipboard
   content are refused already (E0050), so the guard never has to replace a picture. Both guards skip the `png` key.
8. **Keys, node types and paths are never replaced.** A secret named like a type or a path keeps its name in the answer.

## Limits
- With `secret = false` the text is shown everywhere, as in any field.
- After the field is gone or empty, a state or a log line that still has the text shows it, also the message of a panic. The
  program should empty the state as soon as the text is used.
- A changed text (reversed, encoded, split) is not recognised. The number of characters is visible, as on the screen.
- The answer of `call` is not changed, as with the clipboard (ADR 0115). The output of the program is not changed either.
- A `Text` that shows the secret has it in a picture: the picture is what the program draws.
- A text that is part of the secret is hidden too, even when it means something else (a word of four letters of the secret
  shows as `<secret text>` wherever it occurs in an answer). This is the safe side.
- A value that the program sends out is not hidden: `on_change` and `on_submit` get the text by design, and so does a call of
  a service (`dbus.call`, `niri`). The fake log of a service shows the text once no field holds it (golden `inspect/text_field_dbus`).
- A recorded action (`record`) keeps no text in its answer; the record step does not show the text either.
- A text in the message of a panic reaches stderr of the process, as any output of the program does. It does not reach the output
  files of a run, the snapshot files or `reload.status`.
