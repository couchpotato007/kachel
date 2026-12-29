# Clipboard history (`kachel/clipboard`)

`kachel/clipboard` keeps the history of what was copied while the shell runs: texts and pictures, newest first, in memory only.
The history ends with the shell (ADR 0115, #292). A program can list it, put an entry back on the clipboard, delete entries, and set
the limits. Choosing an entry puts it on the clipboard; the user pastes it. No key press is simulated.

On a display the history is read from the Wayland clipboard; see "The Wayland clipboard" below. A run with `--fake clipboard=FILE`
has the fake's entries instead.

## Recording

Only a program that uses the package records. The rule is a property of the program, not of a call: a program into which an
operation of `kachel/clipboard` is compiled records from its start, so a history that begins when a panel is opened does not miss
what was copied before. Without the package nothing is read.

- A text is recorded in full in bytes; an empty text is not.
- A copy that is already in the history moves to the top and keeps its id.
- A copy that a password manager marks as secret is never recorded.
- The primary selection is not recorded.

## The listing

```kachel check
import "kachel/clipboard"
import "std/array"

pub fn main()
  print(len(clipboard.entries()))
end
```

`entries()` is a source: read in a binding, it follows each copy, put, deletion and preview. Each entry is a record `Entry`:

- `id`: an integer, given once in a run and never again, also across a hot reload. It is valid while the entry exists.
- `kind`: `Text` or `Picture`.
- `size`: the bytes of the entry.
- `text`: the first 1000 characters of a text, and `""` for a picture. A longer text is cut there, and never inside a character.
- `width` and `height`: the size of a picture in pixels; 0 for a text, and 0 for a picture that cannot be read.
- `preview`: `None` for a text and until the preview of a picture is made. Then it is a `Bytes` for `Image(value)`, at most 256
  pixels a side. A picture that cannot be decoded has a broken preview with its reason, as `icons.broken` makes one.

Pictures are PNG, JPEG or WebP. Their previews are made on a thread of their own, one at a time; an entry is listed at once, and
its preview is set when it is there. A headless run waits for the previews, so a golden case is stable.

## Actions

- `put(id)` puts the whole entry on the clipboard, in its form, and moves it to the top. An unknown id does nothing.
- `remove(id)` deletes the entry from the history. What is on the clipboard stays.
- `clear()` deletes every entry from the history. What is on the clipboard stays.
- `set_limits({entries, total, entry})` sets the limits and trims the oldest entries at once. The total counts the previews too.

All four are actions: each is an error inside a binding or a `derived` value (E0510, with the names `clipboard.put`,
`clipboard.remove`, `clipboard.clear` and `clipboard.set_limits`). Call them in a handler.

The limits are 100 entries, 32 MiB in all and 8 MiB for one entry by default. A negative number counts as zero. A hot reload brings the
defaults back, but nothing is dropped until the next copy or `set_limits`, so a program that sets larger limits at its start loses
nothing.

## The fake

`--fake clipboard=FILE` gives the copies of a run. The file is a JSON object:

```json
{
  "entries": [{"text": "first"}, {"picture": "photo.png"}, {"text": "pw", "secret": true}],
  "events": [{"after_ms": 500, "copy": {"text": "second"}}]
}
```

- `entries` are recorded in their order when the run starts, so the last one is on top.
- `events` make a copy when their `after_ms` has passed on the fake clock. Their order is the order of time.
- A copy is `{"text": "..."}` or `{"picture": "FILE"}` with the path relative to the file. A copy with `"secret": true` is not
  recorded. A copy needs exactly one of `text` and `picture`.
- A file that is not valid, a picture that cannot be read, and a negative `after_ms` are E0513, and the message names the place.

`--fake-log FILE` writes the accepted actions as JSON lines: `{"Clipboard":{"op":"put","id":0,"kind":"text"}}`,
`{"Clipboard":{"op":"remove","id":1}}` and `{"Clipboard":{"op":"clear"}}`. An unknown id is not logged.

## The Wayland clipboard

On a display a program that uses the package starts a thread of its own (`kachel-clipboard`) with its own connection to
`WAYLAND_DISPLAY`. It reads the selection of the compositor. The protocol is `ext-data-control-v1`, else
`wlr-data-control-unstable-v1`; niri and sway offer both. A run that uses the package and has no protocol, no seat or no display
gives the warning W0028 once for each start, and records nothing (`kachel explain W0028`).

- A text is read in its first text type (`text/plain;charset=utf-8`, `UTF8_STRING`, `text/plain`, `TEXT`, `STRING`). Not valid
  UTF-8 is not recorded. A copy with a text and a picture is recorded as the text.
- A picture is read as `image/png`, `image/jpeg` or `image/webp`, in the bytes it came in.
- A secret is never read: an offer with the type `x-kde-passwordManagerHint` is dropped from its types alone, before anything is
  read from it.
- The primary selection is never read, and neither is a copy of the shell itself (`put` offers a marker type of its own).
- A read that comes to more than the entry limit is closed at once. A read without a byte for 2 s is closed. A new selection
  closes the read before it.
- `put` offers the whole entry to the compositor. A paste that does not take the bytes within 2 s without progress is given up.
- A run that stops using the package stops the thread; a hot reload keeps it, with the history.

The variable `KACHEL_CLIPBOARD_PROTOCOL` chooses the protocol for tests: `wlr`, `ext`, or `none` (which gives W0028). Nothing else
in the run reads it.

## The inspector

`clipboard.history` answers `{"recording": bool, "total": bytes, "entries": [...]}`. Each entry has `id`, `kind` (`"text"` or
`"picture"`), `size`, and headless also `text`, `width` and `height`. On a display (the real clipboard) the answer has no `text`,
`width` or `height`: the content belongs to the user, and an agent sees only the number, kind and size of the entries. `recording` is false when the program does not use the package, when no fake or display answers, or when the
thread failed (W0028); then `entries` is empty. `kachel inspect clipboard.history` prints one line per entry: its id, kind, size, and its text as a JSON
string, or its size in pixels for a picture. An empty history prints nothing, so use `--json` to tell it from a run that does not
record.

The same answer is the MCP tool `clipboard_history`. `fake.log service=clipboard` lists the accepted actions, as above.

## A history to choose from

The sample bar (`examples/bar`, `clip.kl`) shows the history as a panel: `kachel call clipboard toggle` opens it on the focused
output and closes it again. A niri binding does the same:

```
binds {
    Mod+V { spawn "kachel" "call" "clipboard" "toggle"; }
}
```

- Typing searches. The query is split at white space, and an entry matches when every word occurs in its text, case folded. A
  picture matches by the words of `picture WIDTHxHEIGHT`. The newest entry is first, always.
- Up, Down, Page_Up and Page_Down move the choice. The choice is kept by the entry's id, so a copy that arrives while the panel is
  open does not move it.
- Enter, or a click, puts the chosen entry on the clipboard and closes the panel. Escape closes it.
- Ctrl+D deletes the chosen entry. Ctrl+Shift+D asks, and Enter then deletes all entries; any
  other key takes the question back. The pointer has an `x` on the row and `Delete all` below the list, which asks by a second click.
- Opening the history closes the launcher, and opening the launcher closes the history.

The bar records what is copied while it runs, because `clip.kl` uses the package. Taking out `clip.kl`, its mount in `bar.kl` and
its call in `main.kl` ends the recording.

## What is not covered

The history holds what the program sees; it does not follow content that the program changes or keeps. Not covered, as ADR 0115
names them:

- content that the program changed: split into words under 4 characters, turned into a number, or encoded;
- content it still holds after an entry has left the history;
- content drawn by a shader, or a picture the program made itself;
- what it prints to its standard output or to a file.

On a display, the inspector hides the content of the real clipboard from every answer (ADR 0115, point 8), so that no copied text
reaches an agent by accident: `tree`, `state.get`, `logs`, `find`, every error and every other method. A text is hidden when it is
part of an entry (4 characters or more, case and white space not counted, a trailing `…` ignored), when it shares 12 characters in a
row with an entry, when it contains a whole entry of 4 characters or more, or when it equals an entry shorter than 4 characters.
A hidden text is `<clipboard content>`. The keys that Kachel fills from fixed words (a node's kind, a colour, a layout name) are
not compared, but a program's own names (its state and its maps) are. Too much can be hidden, e.g. a label `Close` while an entry
contains that word; that is the safe side.

What stays visible: the answer of `call`, since the program gave it out itself. `find` by a hidden text matches nothing, and the
count does not include it. A `screenshot`, or a `record` with pictures, is refused with E0050 while the surface shows a hidden text
or a preview of an entry; once the history is empty, pictures are made again. A line of the log that holds an entry's content is
replaced by `<clipboard content>` for good when the entry leaves the history (limit, `remove`, `clear`, a reload that ends the
package). Headless, the inspector shows everything: the clipboard of the run is the program's own.
