# Clipboard history (`kachel/clipboard`)

`kachel/clipboard` keeps the history of what was copied while the shell runs: texts and pictures, newest first, in memory only.
The history ends with the shell (ADR 0115, #292). A program can list it, put an entry back on the clipboard, delete entries, and set
the limits. Choosing an entry puts it on the clipboard; the user pastes it. No key press is simulated.

Part A (this guide) has the history, its limits, the actions and the fake. The read of the Wayland clipboard follows in part B, so
until then a display records nothing: the history is listed by a run with `--fake clipboard=FILE` only.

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
- `set_limits({entries, total, entry})` sets the limits and trims the oldest entries at once.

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

## The inspector

`clipboard.history` answers `{"recording": bool, "total": bytes, "entries": [...]}`. Each entry has `id`, `kind` (`"text"` or
`"picture"`), `size`, `text`, `width` and `height`. `recording` is false when the program does not use the package or no fake answers;
then `entries` is empty. `kachel inspect clipboard.history` prints one line per entry: its id, kind, size, and its text as a JSON
string, or its size in pixels for a picture. An empty history prints nothing, so use `--json` to tell it from a run that does not
record.

The same answer is the MCP tool `clipboard_history`. `fake.log service=clipboard` lists the accepted actions, as above.

## What is not covered

The history holds what the program sees; it does not follow content that the program changes or keeps. Not covered, as ADR 0115
names them:

- content that the program changed: split into words under 4 characters, turned into a number, or encoded;
- content it still holds after an entry has left the history;
- content drawn by a shader, or a picture the program made itself;
- what it prints to its standard output or to a file.

The inspector's own answers are not yet filtered for copied content: that is part C of #292, and until it is done an agent sees the
texts of the history in `tree`, `state.get` and the logs of a headless run.
