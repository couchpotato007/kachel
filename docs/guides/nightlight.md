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

## In the sample bar

The control panel of `examples/bar` has a switch "Night light", at 4000 K with a glide of 2 s. Its problem text is shown below it.

## The fake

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

The colours are set through `zwlr-gamma-control-unstable-v1`. niri offers it on a real display, not when nested (as tested), and sway
offers it. When the display cannot be connected, or the
compositor offers no manager, the problem is Missing, and the warning W0032 gives the reason once in the run (`kachel explain W0032`).
When the compositor refuses the colours of an output, the warning gives the same once. The run goes on, and the exit code does not change.
