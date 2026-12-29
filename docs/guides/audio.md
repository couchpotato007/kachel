# Sound (`kachel/audio`)

`kachel/audio` lists the outputs and the microphones of PipeWire, their defaults and volumes, and the streams of the
applications (ADR 0113, #287), and sets their volumes, mutes and defaults (#288). The reading is native and runs on a thread
of its own; the list follows PipeWire while the shell runs. While PipeWire is away the lists are empty and `connected()` is
`false`.

## The devices

```kachel check
import "kachel/audio"

pub fn main()
  match audio.output()
    Some(d) => print("{d.title} at {d.volume}")
    None => print("no output")
  end
end
```

`outputs()` and `microphones()` are sorted by title, then id. A volume is the number `wpctl` shows: 1.0 is 100 %, and a
higher value is given as it is (a volume of 1.4 is shown as 1.4). A device without a title is shown by its name. `id` is
valid only while the device exists; `name` (what `wpctl set-default` takes) stays the same after a restart.

## Streams

`streams()` lists the applications' streams by id. A stream that `listens` only records what an output plays, such as a
level meter or cava; leave those out when you show the sound of the applications:

```kachel check
import "kachel/audio"
import "std/array"

pub fn main()
  let playing = array.filter(audio.streams(), fn(s) not s.listens end)
  print("{len(playing)} playing")
end
```

## Setting

`set_volume(id, volume)`, `set_muted(id, muted)` and `set_default(id)` change a device or a stream, and each answers `Ok(())` or
an `Err` with the reason. They are actions: they are called in a handler, and in a binding they are E0510, as `apps.start`.
The volume is the number `wpctl` shows (1.0 is 100 %). A volume above 1.5 is set to 1.5 and one below 0.0 to 0.0, without an
error, so a step can be added to the volume that the program reads. A mute keeps the volume, and a volume keeps the mute.
`set_default` takes an output or a microphone; a stream is an `Err`.

A reading right after an action gives the new value, also later in the same handler, so two steps in one handler add up. The
errors, in the order the checks come:

- `PipeWire is not connected`
- `there is no device or stream with the id 7`
- `the volume is not a number` (for NaN)
- `the stream 7 cannot be a default device`
- `PipeWire has no default devices`, when PipeWire has no metadata to write the default to

A wheel over an output changes the volume by 0.05 a step (a wheel up is `dy < 0px`), and a middle click mutes it:

```kachel check
import "kachel/audio"

fn set(d: audio.Device, volume: float): string
  match audio.set_volume(d.id, volume)
    Ok(_) => ""
    Err(reason) => reason
  end
end

-- One step of the volume of the default output: up or down.
fn step(up: bool): string
  match audio.output()
    Some(d) => if up then set(d, d.volume + 0.05) else set(d, d.volume - 0.05) end
    None => "no output"
  end
end

-- Mutes the default output, or unmutes it; the volume stays.
fn toggle(): string
  match audio.output()
    Some(d) => match audio.set_muted(d.id, not d.muted) Ok(_) => "" Err(reason) => reason end
    None => "no output"
  end
end

component Volume()
  state error = ""
  Box {
    id = "volume", width = 200px, height = 24px,
    on_wheel = fn(w) error = step(w.dy < 0px) end,
    on_middle_click = fn() error = toggle() end,
    Text { text = "volume {error}" },
  }
end
```

PipeWire keeps what is set while it runs. WirePlumber remembers it: a volume through the route of the device, and the default. The
program does not store either of them itself.

`--fake-log FILE` (with `--fake audio=FILE`) writes each accepted action as one line, and the actions that are refused are not
in it. A volume is the limited one:

```
{"AudioVolume":{"id":40,"volume":0.45}}
{"AudioMute":{"id":40,"muted":true}}
{"AudioDefault":{"id":41}}
```

The inspector reads the same lines with `fake.log service=audio`.

## Headless runs and tests

A run that is headless or writes a snapshot does not connect to PipeWire. Give it a fake with `--fake audio=FILE`, a JSON
file of the devices and streams, and a script of events:

```json
{
  "devices": [
    {"id": 40, "name": "speakers", "title": "Speakers", "volume": 0.4, "default": true},
    {"id": 50, "name": "mic", "title": "Microphone", "input": true}
  ],
  "streams": [{"id": 70, "app": "Firefox", "binary": "firefox", "icon": "firefox"}],
  "events": [
    {"after_ms": 100, "connected": false},
    {"after_ms": 200, "connected": true}
  ]
}
```

Only `id` and `name` of a device, and `id` and `app` of a stream, are required. Each event replaces what it names
(`connected`, `devices`, or `streams` as a whole list) when its time comes on the fake clock (`--fake time=FILE`). While
`connected` is false the program sees empty lists, and they come back with the connection. A file that is not valid
(a negative volume, two entries with one id, a negative `after_ms`) is refused with E0513, and the message names the place.

`--real audio` connects a run to the real PipeWire, also when it is headless: the thread starts at the first use of the
package, and a headless run waits up to three seconds for the first connection. `--real audio` with `--fake audio=FILE`
is E0010. A run that is not headless and has no fake connects to PipeWire by itself at the first use of the package.

## A private PipeWire

`scripts/private-pipewire.sh DIR` starts a private bus, PipeWire and WirePlumber in `DIR`, with three virtual devices:
`Speakers`, `Headphones` (outputs) and `Mic` (a microphone). It needs no compositor. Its `env` file is written last, so
its existence means "ready"; the tests of `kachel-cli` (`nested_niri`) run against it. A program that runs against it
with `--real audio` shows the three devices, and a volume set with `wpctl` shows in the next reading.

## In the sample bar

The sample bar (`examples/bar/sound.kl`, #289) shows the volume of the default output left of the bell: a speaker (one wave
from 1 %, two from 50 %, crossed out when muted or at 0 %) and the percentage. A wheel over it steps the output by 5 %, a
middle click mutes it, and a click opens a panel with a slider for the default output and for the default microphone, a row
for each device (a click makes it the default), and a slider for each program that plays; a program that only listens or
records is left out. Without PipeWire the button says "No audio", without an output "No output".

The panel is a keyboard surface of its own, so the keys work without a click into it: Tab moves over the mute buttons,
the lines and the rows; on a line Left and Down step the volume down, Right and Up step it up, Home sets 0 % and End 100 %,
and `m` toggles its mute; Return on a row makes that device the default; Escape closes the panel.

The panel's calls are the same as the bar's: `kachel call audio raise`, `lower` (a step of the default output), `mute`,
`mute_microphone` (each a toggle) and `set PERCENT` (0 to 100). Each answers the volume after the action, or `muted`, or the
reason of an error. A binding of niri calls them as the launcher is called:

```
Mod+M { spawn "kachel" "call" "audio" "mute"; }
```

## The OSD (`examples/bar/osd.kl`, #290)

The sample bar shows an OSD when the volume of the default output or of the default microphone changes, whoever makes the
change: `wpctl`, another mixer, a key, or the bar itself. It is a card at the bottom centre of the focused output: the
symbol (a speaker or a microphone, crossed out when muted), a track with its fill, and the label ("50%", "130%" or "Muted").
It goes 1.5 s after the last change, and a second change within that time prolongs it; a change of the other kind (the
microphone while the volume shows) replaces the content on the same surface. The OSD takes no click and no focus: its panel
is `click_through` (`surfaces.md`, ADR 0114).

It shows nothing for a value that is there when the bar starts, for a new default device, for PipeWire that goes and comes
back, for a change below 1 %, and for a change made while the audio panel is open; opening the panel hides a shown OSD. Nothing
is kept while it is hidden: no surface and no timer.

The volume keys of niri can call `wpctl` directly, which works without a shell, and the OSD follows the change. At the limit
(a volume at 100 % with `-l 1.0`) a key changes nothing, so no OSD comes:

```
binds {
    XF86AudioRaiseVolume allow-when-locked=true { spawn "wpctl" "set-volume" "-l" "1.0" "@DEFAULT_AUDIO_SINK@" "5%+"; }
    XF86AudioLowerVolume allow-when-locked=true { spawn "wpctl" "set-volume" "@DEFAULT_AUDIO_SINK@" "5%-"; }
    XF86AudioMute allow-when-locked=true { spawn "wpctl" "set-mute" "@DEFAULT_AUDIO_SINK@" "toggle"; }
    XF86AudioMicMute allow-when-locked=true { spawn "wpctl" "set-mute" "@DEFAULT_AUDIO_SOURCE@" "toggle"; }
}
```
