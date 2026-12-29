# Backlight (`kachel/brightness`)

`kachel/brightness` lists the displays that the kernel lists as a backlight (`/sys/class/backlight`), with their value, and sets
their level (ADR 0114, #291). The setting goes through logind (`SetBrightness` on the system bus), so it needs no root and no
helper program. The reading is native: it follows the kernel's backlight events while the shell runs, and it reads nothing on a
timer. Without a backlight the list is empty.

External monitors (DDC/CI) are not part of the package: a monitor that has its own brightness is not listed.

## The displays

```kachel check
import "kachel/brightness"

pub fn main()
  match brightness.display()
    Some(d) => print("{d.name} at {d.value}")
    None => print("no backlight")
  end
end
```

`displays()` lists them in this order: the firmware displays, then the platform ones, the raw ones and any other type, and by name
within each type. `display()` is the first of them: the kernel can list one panel twice, and its documentation prefers the firmware,
platform and raw entries in that order. A display's `value` is its level over its maximum, from 0.0 to 1.0, and `levels` is the
maximum. A reading right after a set gives the value that was asked for, also while logind has not answered yet.

## Setting

`set(name, value, callback)` sets the level of the display `name` to `value`. A value outside 0.0 to 1.0 is limited to it, and the
level is rounded to the nearest one of the display. The callback runs exactly once, with `Ok(())` or an `Err` with the reason:

```kachel check
import "kachel/brightness"

pub fn main()
  brightness.set("intel_backlight", 0.5, fn(r) show(r) end)
end

fn show(r: Result[(), string])
  match r
    Ok(_) => print("ok")
    Err(reason) => print(reason)
  end
end
```

The reasons are:

- `there is no display with the name "x"`
- `the brightness is not a number` (for NaN)
- `logind refused: MESSAGE`, which is the name of the error when its message is empty; this also comes when there is no logind on the
  system bus

When logind refuses, the value is the kernel's again. A set is an action: it is called in a handler, and in a binding or a `derived`
value it is E0510.

A value of 0.0 switches the light off. A program that sets the brightness from keys should keep a floor of one level, so that a
screen never goes dark by a key press.

## The fake

`--fake brightness=FILE` runs the package from a JSON file, for tests and for agents, with no backlight:

```json
{
  "displays": [
    {"name": "intel_backlight", "brightness": 400, "max": 1000, "type": "raw"}
  ],
  "refuse": "busy",
  "events": [
    {"after_ms": 500, "displays": [{"name": "intel_backlight", "brightness": 700, "max": 1000}]},
    {"after_ms": 900, "refuse": null}
  ]
}
```

`type` is `raw` when a display gives none. `refuse` makes every set fail as logind does (`logind refused: busy`), and an event can set
it again or clear it with `null`. A set is accepted at once: the level changes, and the accepted set is recorded in the fake log
(`--fake-log FILE`, read with `kachel call` or the inspector as `fake.log service=brightness`), one JSON line each:
`{"Brightness":{"name":"intel_backlight","level":450}}`. A refused set is not in the log. The events are the script: each replaces
the displays or the refusal it names when its time comes.

The file is checked when it is read (E0513): a maximum that is not above zero, a level outside 0 to the maximum, two displays with
one name, and a negative `after_ms` are refused, and the message names the place.

## The real backlight

`--real brightness` connects a run to the kernel's backlight and to logind. A run that is not headless, that writes no snapshot and
that has no fake connects to it by itself. A headless run without `--real brightness` has no display: its list is empty, and a set
is the error `there is no display with the name ...`. A run with `--real brightness` and `--fake brightness=FILE` is E0010.

A set needs the system bus, so a headless run with `--real brightness` also needs `--real dbus`; without it the set is answered with
an error. The kernel's directory can be replaced for tests with `KACHEL_BACKLIGHT_DIR`.

If the kernel's uevent socket cannot be opened, the warning W0027 is given once, and the values are read at the first use and after
each set (`kachel explain W0027`).

## The sample bar (`examples/bar`, #291)

`kachel call brightness change N` moves the backlight of the first display by N percent (`+5`, `-5`), in
`examples/bar/brightness.kl`. A step is at least one level of the display, so a display with 7 levels moves one level per call.
The value is held between the floor, which is one level or 1 % (whichever is higher), and 100 %. A display below the floor
goes up normally, and a step down leaves it. `0` changes nothing. The answer is the value after the call, in percent
(`"75%"`); with no display the answer is an error. A call that moves nothing sends no set.

The OSD of the bar (`audio.md`, ADR 0114) shows the brightness as its third kind: a sun, the track and the label ("40%"),
for 1.5 s after the last change. It follows the value, not the key, so an event of the kernel shows it too. A change while the
audio panel is open shows nothing. A set that logind refuses is one line of the program log
(`brightness: logind refused: ...`), and the value stays.

The niri keys call the bar; a held key repeats:

```
binds {
    XF86MonBrightnessUp allow-when-locked=true { spawn "kachel" "call" "brightness" "change" "+5"; }
    XF86MonBrightnessDown allow-when-locked=true { spawn "kachel" "call" "brightness" "change" "-5"; }
}
```

The bar must run for the call to answer (`kachel call` needs the running shell, see `calls.md`).
