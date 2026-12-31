# Idle (`kachel/idle`)

`kachel/idle` tells whether the user has done nothing for a time (ADR 0118, #311). It has one source, `longer_than(time)`. What happens
then is program code: the package locks nothing and switches nothing off.

```kachel check
import "kachel/idle"
import "kachel/shell"

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 32px}, Bar {})
end

component Bar()
  shell.on_change(fn() idle.longer_than(300s) end, fn(away)
    if away then print("away for five minutes") else print("back") end
  end)
  Text { text = if idle.longer_than(10s) then "idle" else "active" end }
end
```

The source is true from the moment the time has passed without input, and false again at the next input. Input is what the compositor
counts: keys, pointer, touch.

- **A time counts from its first read.** Read it in a binding, a `derived` value or `shell.on_change`, where it is read from the start. A
  first read in a handler starts the count there, so it gives false.
- **The time can come from a state or a setting.** A new time is a new count. Several times at once are independent of each other.
- **The shortest time is 1 s.** A shorter one, also `0s` and a negative one, counts as 1 s. The longest is about 49 days.
- **Programs that keep the session awake are respected.** While a video player tells the compositor to stay awake, the source stays false.
- **A hot reload goes on with the count.** A user who was idle before it is idle after it.

**Without a running shell nothing happens.** The shell decides what follows from idleness, so a shell that is not running does not lock
the session. If that matters, `kachel lock` can be bound to a key or started by another program (`kachel doc guide lock`).

## The fake

A headless run is never idle. `--fake idle=FILE` gives the times of input in ms since the start of the run, on the clock of the run
(`--fake time=FILE`, moved with `kachel inspect clock.advance`):

```json
{"input_ms": [1000, 90000]}
```

With this file `longer_than(10s)` is true from 11 s to 90 s, and again from 100 s. An input at the very moment a time is over wins: the
source stays false. An empty list means that the user never does anything. The file is checked when it is read (E0513).

## On a display

The state comes from the compositor through `ext-idle-notify-v1`, which niri and sway offer. When the compositor does not offer it, or
the connection is lost, the warning W0031 gives the reason once in a run, every source stays false, and the shell goes on
(`kachel explain W0031`).
