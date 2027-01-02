# Night light (`kachel/nightlight`)

`kachel/nightlight` makes every display warmer, slowly, and gives the colours back at once. It is the colour temperature of the
displays (ADR 0121, #347): `set(kelvin, over)` glides to a temperature, `off()` ends it, and two values show what is wanted and what
stands in the way. 6500 K is neutral; a lower temperature is warmer. The temperature is kept within 1000 to 10000 K.

```kachel check
import "kachel/nightlight"
import "kachel/shell"

pub fn main()
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 40px}, Panel {})
end

component Panel()
  Row { align = Center,
    Box {
      id = "warm", width = 200px, height = 32px, paint = [Fill(#334155ff)],
      on_click = fn() nightlight.set(4000, 2s) end,
      Text { id = "warm_label", text = "Warm" },
    },
    Box {
      id = "off", width = 200px, height = 32px, paint = [Fill(#334155ff)],
      on_click = fn() nightlight.off() end,
      Text { id = "off_label", text = "Off" },
    },
  }
end
```

## The functions

- `set(kelvin: int, over: Duration)`: an action. The colours glide to the temperature over the time; a time of 0 is at once. A second
  `set` during a glide starts from the colour that is shown. The time of a glide is the glide's own; the thread changes the ramp at
  most every 50 ms, and only when the ramp changes.
- `off()`: an action. The colours are given back at once, without a glide.
- `temperature(): Option[int]`: a source. The temperature that is wanted, or None while the night light is off. It is the value of the
  last `set`, not the colour that is shown during a glide.
- `problem(): Option[Problem]`: a source. `Problem` is `{kind: Kind, text: string}`, and `Kind` is `Missing` or `Taken`.
  - `Missing`: there is no display to set the colours on, or the compositor offers no `zwlr_gamma_control_manager_v1`. Nothing is set.
  - `Taken`: the compositor refused the colours of an output while the night light is on: another program holds them, or the output
    cannot take a gamma table (sway's headless output does not, and the protocol does not tell which). That output keeps its colours; the
    other outputs are set. The problem stays until the next `set` asks the compositor again: it goes then, if the output is free.

Both actions are not allowed in a binding or a `derived` value (E0510). Read the sources in bindings, and call the actions in handlers.

## What is held

The package holds a gamma control for each output only while the night light is on. `off` destroys them, and that gives the colours
back. A new output that appears while the night light is on gets the wanted temperature at once. A monitor that is plugged in later
is therefore warm too.

A hot reload keeps the controls, so the colours do not flash. A reloaded program that does not use the package any more gives the
colours back, and so does the end of the shell. A program uses the package when one of its files imports `kachel/nightlight`, or when
an operation of the package is in it: a program that sets the colours only from a click still keeps them on a reload.

A run without a display (`--headless`, no `--fake nightlight=FILE`) is Missing and touches nothing.

## Following the sun, or fixed times

`follow(plan, day, night, over)` makes the temperature follow a plan from now on (ADR 0121, #348). The plan is a `Plan`:
`Place(latitude, longitude)` (degrees, east positive) follows the sun of the place, with its rise and set; `Times(start, end)` is the
night from `start` to `end`, in minutes after midnight of the local time, over midnight too (`Times(1320, 360)` is 22:00 to 06:00).
`day` and `night` are the temperatures of the two parts, in Kelvin; 6500 or more means off, and then the colours are given back (after the glide).
At a change the colours glide over `over`. At the start, after a sleep and after a jump of the clock the right temperature is there
at once, without the glide.

```kachel check
import "kachel/nightlight"
import "kachel/shell"

pub fn main()
  nightlight.follow(nightlight.Place(52.52, 13.405), 6500, 3000, 2s)
  shell.bar({output = "HEADLESS-1", anchor = Top, height = 40px}, Panel {})
end

component Panel()
  Text { id = "following", text = if nightlight.following() then "following" else "held" end }
end
```

- `unfollow()` ends the follow (and a hold) and leaves the colours as they are. Called again with the same plan (a reload, or `start` again) it
  changes nothing that shows, and a hold stays.
- `following(): bool` is true while the plan is in charge. `until(): Option[Time]` is the time up to which a `set` or `off` of the
  program holds the temperature.
- **The user's switch wins until the next change.** A `set` or `off` of the program during a follow holds the temperature until the
  next sunrise, sunset or fixed time; then the plan goes on. `following()` is false meanwhile, and `until()` gives that time.
- A follow sets a timer for the next change, and checks the wall clock at least once a minute (the check is what sees a sleep or a
  jump of the clock; a monotonic timer does not run while the machine sleeps). So nothing wakes the shell more often than once a
  minute, and a change is seen within a minute of its time. A change of the zone is seen at the next check too.
- A place that has no sunset for more than about a year (a polar night or day) has no next change: the temperature stays what it is.
- The formula is NOAA's (rise and set, not the twilight); it is accurate to about two minutes.
- `sun(at, latitude, longitude): Sun`, `night(at, plan): bool` and `next_change(at, plan): Option[Time]` are the pure parts: they give
  the rise and the set of the local day of `at` (`Rises(Time, Time)`, `AlwaysUp` or `AlwaysDown`), whether the night light is on at
  `at`, and the next change after it. They read the zone of the clock, as `time.format` does.

## The fake

A fake clock with `events` (`--fake time=FILE`, ADR 0025) can jump the wall clock or change the zone at a time of the run, which is how
a sleep or a change of the zone is tested:

```json
{"start": "2026-06-21T19:00:00Z", "events": [{"after_ms": 32400000, "to": "2026-06-22T20:30:00Z"}, {"after_ms": 33000000, "tz": "Asia/Tokyo"}]}
```

`to` sets the wall clock at that time of the run; the timers go on as the monotonic clock does, so they are not moved. `tz` changes the
zone. An event has one or both, and a bad time or zone says its place (`events[1].tz`, E0009).

`--fake nightlight=FILE` gives the outputs and the script of the run, on the clock of the run:

```json
{
 "outputs": ["eDP-1"],
 "events": [
  {"after_ms": 1000, "taken": true},
  {"after_ms": 1500, "taken": false},
  {"after_ms": 2000, "outputs": ["eDP-1", "DP-1"]}
 ]
}
```

`taken` says whether another program controls the colours, `missing` whether the compositor has no manager. A set while the fake is
missing is refused. A set while it is taken is wanted and logged, as with the display: the problem is Taken while the night light is on,
and it stays until a set finds the output free. A new output gets the wanted temperature and is logged. The fake does not glide; a set shows its
temperature at once. The actions are in the fake log (`kachel inspect fake.log service=nightlight`), one JSON line each, for example
`{"Nightlight":{"set":4000,"over_ms":2000}}` and `{"Nightlight":"off"}`. The file is checked when it is read (E0513).

## On a display

The colours are set through `zwlr-gamma-control-unstable-v1`. niri offers it on a real display, not when it
runs nested in another compositor; sway offers it too. When the display cannot be connected, or the compositor offers no manager, the problem is Missing, and the warning W0032 gives the reason once in the run (`kachel explain W0032`).
When the compositor refuses the colours of an output, the warning gives the same once. The run goes on, and the exit code does not change.

## What is not checked on real hardware

The tests run on the fake and on a display of their own without a screen. Not checked on real hardware: how the colours and a glide look, a
reload without a flash, a monitor that is plugged in later, and the changes after a real sleep or a real change of the time zone.
