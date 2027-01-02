# Backlight (`kachel/brightness`)

`kachel/brightness` lists the displays that the kernel lists as a backlight (`/sys/class/backlight`), with their value, and sets
their level (ADR 0114, #291). The setting goes through logind (`SetBrightness` on the system bus), so it needs no root and no
helper program. The reading is native: it follows the kernel's backlight events while the shell runs, and it reads nothing on a
timer. Without a backlight the list is empty.

External monitors (DDC/CI) are listed too, after the backlights, as `ddc:CONNECTOR` (see "External monitors" below).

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

`output` is the connector that niri names the display's output by (`eDP-1`), or `None` when it is not known. It is found from the
kernel's link of the backlight to its connector, and when there is no such link from the one internal panel (`eDP`, `LVDS` or `DSI`)
that is connected, if there is exactly one. The EDID is never read. With more than one display, `output` is how a program tells them apart.

## Setting

`set(name, value, callback)` sets the level of the display `name` to `value`. A value outside 0.0 to 1.0 is limited to it, and the
level is rounded to the nearest one of the display. The callback runs exactly once, with `Ok(())` or an `Err` with a `Problem`, which has a `kind` and a `text` that fits one line:

```kachel check
import "kachel/brightness"

pub fn main()
  brightness.set("intel_backlight", 0.5, fn(r) show(r) end)
end

fn show(r: Result[(), brightness.Problem])
  match r
    Ok(_) => print("ok")
    Err(problem) => print(problem.text)
  end
end
```

The kinds are:

- `NoDisplay`: no display has the name, as in `there is no display with the name "x"`
- `Invalid`: the value is not a number (NaN), as in `the brightness is not a number`
- `Missing`: there is no logind on the system bus
- `NotAllowed`: logind or the system's permissions refuse
- `TimedOut`: the answer did not come in time
- `Refused`: any other answer of logind, as in `logind refused: MESSAGE` (the name of the error when its message is empty)

A program matches on the kind, and shows the text.

When logind refuses, the value is the kernel's again. A set is an action: it is called in a handler, and in a binding or a `derived`
value it is E0510.

A value of 0.0 switches the light off. A program that sets the brightness from keys should keep a floor of one level, so that a
screen never goes dark by a key press.

## External monitors

A monitor connected over DisplayPort or HDMI is a display too, when its brightness answers DDC/CI. Its name is `ddc:` and its connector (`ddc:DP-1`),
its `output` is the connector, and its `levels` is the maximum that the monitor tells. Two monitors of one model are told apart by the connector.
`set` works the same way, and its callback waits for the monitor's answer. Several sets to one monitor are joined: the last value is written, and each
caller gets the answer of the write that carries its value. A monitor that is asleep or does not answer is not in the list, and a set of it is answered
with `TimedOut` and the text `the monitor does not answer`. A monitor is read when the program first asks, and when a monitor is plugged or unplugged;
a change made with the monitor's own buttons shows at the next read. A real monitor is listed once its first read has answered: `displays()` does not wait
for a slow monitor, so a program that starts with it may not see it yet.

`external()` says what the machine allows:

- `Ready`: the monitors may be used (also when none is connected).
- `NoBus`: a monitor is connected, and the machine has no `/dev/i2c-*`. The kernel module `i2c-dev` is not loaded.
- `NoAccess`: the `/dev/i2c-*` devices exist, and the user may not open them.
- `Unknown`: this run has not looked at the monitors (a headless run without `--real brightness`).

To make `NoBus` and `NoAccess` go away:

- NixOS: `hardware.i2c.enable = true;`, and add the user to the group `i2c`.
- Other systems: load the module `i2c-dev` (`modprobe i2c-dev`, or a file in `/etc/modules-load.d/`), and give the user access to the devices with the
  udev rule or the group of your `ddcutil` package.

```kachel check
import "kachel/brightness"

pub fn main()
  match brightness.external()
    brightness.Ready => print("monitors may be used")
    _ => print("monitors are not usable")
  end
end
```

## The fake

`--fake brightness=FILE` runs the package from a JSON file, for tests and for agents, with no backlight:

```json
{
  "displays": [
    {"name": "intel_backlight", "brightness": 400, "max": 1000, "type": "raw", "output": "eDP-1"}
  ],
  "refuse": "busy",
  "events": [
    {"after_ms": 500, "displays": [{"name": "intel_backlight", "brightness": 700, "max": 1000}]},
    {"after_ms": 900, "refuse": null}
  ]
}
```

`type` is `raw` when a display gives none, and `output` is absent when it is not known. A display with `"type": "ddc"` is an external monitor:
its `name` must be `ddc:` and its `output`, and `delay_ms` is the time of each transaction (a slow monitor, run on the fake clock), and `silent: true` is a monitor that does not answer. A monitor that misses a read (no answer) is read again 2 s, 10 s and 60 s after
the miss, and then not again until the next change of the displays; `"silent": 1` in a fake file is one read that misses.
The top-level `external` is `ready`, `nobus`, `noaccess` or `unknown`, and gives the state of the rights. `refuse` makes every set fail as logind does (`logind refused: busy`), and an event can set
it again or clear it with `null`. A set is accepted at once: the level changes, and the accepted set is recorded in the fake log
(`--fake-log FILE`, read with `kachel call` or the inspector as `fake.log service=brightness`), one JSON line each:
`{"Brightness":{"name":"intel_backlight","level":450}}`. A refused set is not in the log. The events are the script: each replaces
the displays or the refusal it names when its time comes.

The file is checked when it is read (E0513): a maximum that is not above zero, a level outside 0 to the maximum, two displays with
one name, an empty `output`, and a negative `after_ms` are refused, and the message names the place.

## The real backlight

`--real brightness` connects a run to the kernel's backlight and to logind. A run that is not headless, that writes no snapshot and
that has no fake connects to it by itself. A headless run without `--real brightness` has no display: its list is empty, and a set
is the error `there is no display with the name ...`. A run with `--real brightness` and `--fake brightness=FILE` is E0010.

A set needs the system bus, so a headless run with `--real brightness` also needs `--real dbus`; without it the set is answered with
an error. The kernel's directories can be replaced for tests with `KACHEL_BACKLIGHT_DIR` (the backlight) and `KACHEL_DRM_DIR` (the connectors).

If the kernel's uevent socket cannot be opened, the warning W0027 is given once, and the values are read at the first use and after
each set (`kachel explain W0027`).

## Keys and the OSD

A program that moves the backlight by keys takes a step of N percent, and at least one level of the display, so a display with 7
levels moves one level per call. The value is held between the floor, which is one level or 1 % (whichever is higher), and 100 %. A
display below the floor goes up normally, and a step down leaves it. A step of 0 changes nothing, and a step that moves nothing sends no
set. A program that sets the brightness from a slider keeps the same floor, so that a drag to the left end does not turn the screen off.

A program that shows the brightness in an on-screen display follows the value, not the key, so that a change of the kernel (a key of
the keyboard, another program) shows it too. A set that logind refuses is one line of the program log, and the value stays.

The niri keys call the bar; a held key repeats:

```
binds {
    XF86MonBrightnessUp allow-when-locked=true { spawn "kachel" "call" "brightness" "change" "+5"; }
    XF86MonBrightnessDown allow-when-locked=true { spawn "kachel" "call" "brightness" "change" "-5"; }
}
```

A program that answers `kachel call` must be running for the call to answer (see `calls.md`).

## What is not checked on real hardware

The tests run on the fake and on stand-in files, never on a real monitor. Not checked on real hardware: that a real monitor answers over
DDC/CI (a slow one, and one behind a DisplayPort connection), the rights on a real `/dev/i2c-*`, and a real backlight of a laptop.
