# Services

Connections to the outside: `std/json`, `std/re`, `std/time`, `std/proc`, `std/fs` and `kachel/niri`.

## std/json and serde

`serde` holds for numbers, `bool`, `string`, `()`, `Length`, `Duration`, `Color`, tuples, records, arrays, maps with
string keys and enums; functions, ranges and other map keys do not (`E0310`). `json.encode(v)` is compact JSON.
`json.decode(s): Result[a, string]` takes its type from the expected type, which must be known (`E0323`) and must be a
call (`E0324`). A function with `where serde a` may decode into its own `a`: the type comes from each call of the
function, also through other generic functions and packages; a variable that nothing fixes, or a use that does not fix
the variable of the function, is `E0323` (ADR 0124). Records are objects; a `None` field is left out; enums are tagged by name (`{"Circle": 1.5}`). A wrong
shape is `Err` with the JSON path (ADR 0020).

A function with `where serde a` decodes into `a`, and each call fixes `a`:

```kachel run
import "std/json"

fn load(text: string, default: a): a where serde a
  match json.decode(text)
    Ok(value) => value
    Err(_) => default
  end
end

pub fn main()
  let n: int = load("7", 0)
  let names: [string] = load("[\"ann\", \"bo\"]", [])
  print([n, len(names)])
  print(load("not json", "none"))
end
```

```output
[7, 2]
none
```

```kachel run
import "std/json"

type Item = {id: int, hint: Option[string]}

pub fn main()
  let item: Item = {id = 1, hint = None}
  print(json.encode(item))
  let back: Result[Item, string] = json.decode("\{\"id\": 2}")
  print(back)
end
```

```output
{"id":1}
Ok({hint = None, id = 2})
```

Reference: `kachel doc std/json`.

## std/re

`std/re` uses the dialect of the Rust `regex` crate (ADR 0021). `Regex` is a built-in type: `==` on it is `E0310`.
A bad pattern gives `Err` with the parser's one-line message. `captures` has `None` for a group that did not take part;
`named` lists only the named groups that did.

```kachel run
import "std/re"
import "std/result"

pub fn main()
  let wifi = result.unwrap(re.compile("^(?P<active>[^:]*):(?P<ssid>[^:]*):(?P<signal>\\d+)"))
  print(re.named(wifi, "yes:Home WiFi:78:WPA2"))
end
```

```output
Some(map{"active": "yes", "ssid": "Home WiFi", "signal": "78"})
```
Reference: `kachel doc std/re`.

## Async, sources and std/time

`Async[a]` is `Pending | Done(a)` (prelude), the value of a slow source (SPEC 9.2). A source is opened once per call
site and owner; reading it is tracked like a `state` (ADR 0025).

`Time` is a built-in type: UTC milliseconds since the epoch, shown as RFC 3339. It compares, but has no arithmetic: `time.current()`
is the time now, in an action or a handler (not in a binding: E0510), `time.between(start, end)` is the `Duration` from one time to
another (negative when `end` is earlier) and `time.plus(t, d)` the time `d` after `t` (ADR 0107). The two are pure and may be
used anywhere; an overflow panics (E0501), as an int does.

```kachel run
import "std/time"

pub fn main()
  print("now")
  time.after(10ms, fn() print("later") end)
end
```

```output
now
later
```

A run ends when `main` has returned and no timer is pending; a live source keeps it running. `--fake time=FILE` (for
`run` and `render`) replaces the clock with `{"start", "tz", "until"}` (RFC 3339 times, IANA zone; `tz` defaults to UTC,
`until` to start plus 60s); the loop jumps from timer to timer and stops after `until`. A panic in a callback aborts
only that callback and is reported; the exit code is 101.
`time.format(t, format)` shows a time in the local zone. The zone is the one of the `--fake time` file; else the one of `TZ` when
it is set; else the zone of the system, which `/etc/localtime` links to. A change of the system's zone reaches every shown time
while the program runs (ADR 0025). UTC is used when none of them names a known zone, and when `/etc/localtime` is a copied file
and no link. `shell.on_change` calls its handler only when the text it reads is another one in the new zone.
Reference: `kachel doc std/time`.

## Processes (`std/proc`)

A command is an argv array, never a shell string (`["sh", "-c", s]` runs a shell line; SPEC 9.3, ADR 0026).

```kachel run
import "std/proc"
import "std/str"

pub fn main()
  proc.spawn(["echo", "hi"], proc.defaults, fn(r)
    match r
      Ok(o) => print("{o.status} {str.trim(o.stdout)}")
      Err(e) => print(e)
    end
  end)
  print("started")
end
```

```output
started
0 hi
```

Under `--fake time` the clock waits while a child runs; children still running at the end are killed.
Reference: `kachel doc std/proc`.

## Files (`std/fs`)

`fs.read(path)` reads a small text file now: `Ok(text)`, or `Err` for a file that is missing, a directory, not UTF-8 or
longer than 1 MiB. A path starts with `/`, or with `~/` for the home directory (ADR 0093). `fs.write(path, text, callback)`
is an action: it makes the missing directories, replaces the file without leaving half of it, and calls `callback` with
`Ok(())` or `Err(text)` as a handler. `fs.state_dir()`, `fs.config_dir()`, `fs.cache_dir()` and `fs.home_dir()` give the
directories of the user, following `$XDG_STATE_HOME` and its neighbours.

A read in a binding or `derived` value is `E0510`, and so is a write there: read the file in `main`, in a handler or in
the first value of a `state`.

```kachel check
import "std/fs"

state choice = remembered()

fn remembered(): string
  match fs.read("~/.local/state/demo/choice")
    Ok(text) => text
    Err(_) => "none"
  end
end

pub fn save(text: string)
  fs.write("~/.local/state/demo/choice", text, fn(r)
    match r
      Ok(_) => print("saved")
      Err(e) => print(e)
    end
  end)
end
```

The example is checked, not run: the checked examples of this guide run without a fake, and a run would write the real home.
`--fake fs=DIR` (for `run` and `render`) gives the files of a directory `DIR` that stands for `/`; the home directory is
`/home/user` there. Writes stay in memory, later reads see them, and each write is recorded with `--fake-log FILE` as
`{"WriteFile": {"path", "text"}}`; `fake.log service=fs` in the inspector gives the same lines. `DIR` itself is not changed.

`fs.watch(path)` and `fs.list(path)` are sources (ADR 0093): a binding reads them like `time.now`, and they update when the
file or the directory changes. Use `watch` for a file that another program writes and the shell shows (a setting, a state),
and `read` for a file that is read once, at the start or in a handler. A file is read when its writer closes it, at most
every 100 ms; a missing file is `Err` until it appears, and a file that is deleted and made again is picked up. `list`
gives `Entry` values (`{name, kind, modified}`, `kind` is `File`, `Dir` or `Other`), sorted by name, hidden ones too; a
link is what it points to. Both follow links, and a missing directory is picked up when it appears. The example lists the
pictures of a directory, filtered by the end of the name and newest first:

```kachel check
import "kachel/shell"
import "std/fs"
import "std/array"
import "std/str"

fn is_picture(e: fs.Entry): bool
  e.kind == fs.File and str.ends_with(e.name, ".png")
end

fn name_of(p: (Time, string)): string
  let (_, name) = p
  name
end

fn newest_first(entries: [fs.Entry]): [string]
  let timed = array.map(array.filter(entries, is_picture), fn(e) (e.modified, e.name) end)
  array.map(array.reverse(sort(timed)), fn(p) name_of(p) end)
end

-- The names of the pictures of `dir`, newest first.
pub fn pictures(dir: string): [string]
  match fs.list(dir)
    Ok(entries) => newest_first(entries)
    Err(_) => []
  end
end

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 30px}, Text { text = show(pictures("~/Pictures")) })
end
```

Under `--fake fs=DIR` the files of `DIR` have the time 1970-01-01, and the files the program writes have the fake time of the
run, so a golden test can check them.

Reference: `kachel doc std/fs`.

## kachel/niri

`import "kachel/niri"` is the niri compositor (SPEC 9.4, ADR 0027). Types follow niri's IPC; outputs are in their logical
layout; disabled outputs are not listed.

`niri.monitors` lists the connected monitors, also those that are off (ADR 0094): make, model, serial number, the modes
they report and the current one, VRR, and as `output` the area they show, or `None` when they are off. Bars go on
`niri.outputs` (`shell.each_output`); a program that arranges monitors reads `niri.monitors`. niri has no event for
monitors, so they are read again when the workspaces change, when niri loaded its configuration, and when Wayland reports
a change of an output.

Without `--fake niri=FILE` the state comes from the niri socket `$NIRI_SOCKET` (ADR 0029): its event stream, and actions
on a connection of their own. Without the variable there is no backend (`W0002`): the sources are empty and actions do
nothing. A lost connection is reported once (`W0004`) and retried after 1s, doubling to 30s; a refused action is
`W0005`; an unusable line is skipped with `W0006`.

`niri.keyboard_layouts()` lists the configured keyboard layouts (ADR 0121, #354): `index`, the name as niri gives it (such as `English (US)`) and
`current`. It follows niri's events, so it changes when a layout is switched by a key or by another program. `niri.switch_keyboard_layout(INDEX,
callback)` switches to the layout at INDEX. The callback runs once: with `Ok` when the switch was sent, or with `Err`: `there is no keyboard
layout N` (nothing is sent), `niri has no keyboard layouts` (there is no connection to niri), or `the connection to niri ended before it
reported its keyboard layouts`. A switch called before niri has reported its layouts waits for them, so the first switch of a program is
sent. niri's own answer to the switch is not waited for, so a refusal of niri is only logged (`W0005`). The configuration of niri is not
edited: a layout that is not configured cannot be added here.

`niri.change_monitor(NAME, CHANGES, callback)` changes a monitor at runtime (ADR 0094). The changes are the enum `Change`:
`TurnOn`, `TurnOff`, `SetMode` (one of the monitor's `modes`), `SetScale`, `SetTransform`, `MoveTo`, `SetVrr`, and `AutoMode`,
`AutoScale`, `AutoPosition` to let niri choose. They are applied in order, the first refusal ends the list, and what was
applied before it stays. `Ok` means niri accepted them; `niri.monitors` shows the result a moment later. niri forgets the
change when it ends.

```kachel check
import "kachel/niri"

fn rotate(name: string)
  niri.change_monitor(name, [niri.SetTransform(niri.Rotated90), niri.AutoPosition], fn(r)
    match r
      Ok(_) => print("done")
      Err(e) => print(e)
    end
  end)
end
```

`niri.spawn(["firefox", "--new-window"])` starts a program as a child of niri, so it outlives the shell (ADR 0082).
A menu starts its programs this way; `std/proc.spawn` is killed with the shell, so it is not used for that.

`niri.power_off_monitors()` switches every monitor off; niri switches them on again at the next input (ADR 0118).

`--fake niri=FILE` (for `run` and `render`) gives the state of a file in niri's JSON shapes: `outputs`, `workspaces`,
`windows`, and `events` as `{"after_ms": N, "event": ...}` on the loop's clock (an unknown id is `W0003`). An
entry with `"plug": OUTPUT` or `"unplug": "DP-2"` in place of `event` connects or disconnects a monitor. Actions are
recorded with `--fake-log FILE`, one JSON line each, such as `{"FocusWorkspace":{"reference":{"Id":3}}}`. A change of a monitor is
one line per change, `{"Output":{"output":"DP-1","action":{"Scale":{"scale":{"Specific":1.5}}}}}`; the fake applies it and
places the monitors as niri does. `"refuse": {"DP-2": "no"}` in the file makes it refuse each change of that monitor, with that reason.
`kachel render --advance MS` runs the loop for MS ms before the snapshot.

```json fake=niri
{"outputs": {}, "workspaces": [], "windows": [{"id": 2, "title": "browser", "app_id": "firefox", "pid": null, "workspace_id": 1, "is_focused": false, "is_floating": false, "is_urgent": false, "layout": {"pos_in_scrolling_layout": null, "tile_size": [100.0, 100.0], "window_size": [100, 100], "tile_pos_in_workspace_view": null, "window_offset_in_tile": [0.0, 0.0]}, "focus_timestamp": null}], "events": []}
```

```kachel run fake=niri
import "kachel/niri"
import "std/time"

pub fn main()
  niri.focus_window(2)
  time.after(10ms, fn()
    match niri.focused_window
      Some(w) => print(w.id)
      None => print("none")
    end
  end)
end
```

```output
2
```
Reference: `kachel doc kachel/niri`.
