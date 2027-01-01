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

## Cards and profiles

`cards()` lists the cards of the sound server by title, then id. A card is listed also when it is off: its profile is "off",
and then none of its devices is listed. `card_of(device)` gives the card of an output or a microphone, and `None` for a
virtual one. The codec of a headset is a profile of its card: a card offers its `profiles`, and `profile` is the index of the
active one (`None` while PipeWire has not said it; a card that is off has the profile named "off"). An unavailable profile is one that PipeWire says is not available (`available`
is `false`); it can be chosen all the same.

```kachel check
import "kachel/audio"
import "std/array"

pub fn main()
  let off = array.filter(audio.cards(), fn(c)
    array.any(c.profiles, fn(p) p.name == "off" and c.profile == Some(p.index) end)
  end)
  print("{len(off)} cards are off")
end
```

`set_profile(card, profile)` chooses a profile and answers `Ok(())` or an `Err`. The choice is shown at once, and it stays
shown until PipeWire reports it, at most five seconds (a headset needs seconds to change its codec). The session manager
(WirePlumber) may choose another profile than the one set, for example when the chosen one is not available: the reading
then shows the profile that PipeWire reports, not the one that was asked for.

```kachel check
import "kachel/audio"

pub fn main()
  match audio.set_profile(30, 2)
    Ok(_) => print("chosen")
    Err(reason) => print(reason)
  end
end
```

The errors, in the order of the checks: `PipeWire is not connected`, `there is no card with the id 7`, `the card 30 has no
profile 4`.

## Ports

`ports(device)` lists the ports of an output or a microphone in PipeWire's order: a jack or an output of the card, with its
`index`, `name`, `title`, `plug` (`Plugged`, `Unplugged` or `Unknown`, as PipeWire says) and `chosen`. A device without
ports gives an empty list. `set_port(device, port)` chooses a port. A port can be chosen while it is unplugged, and a chosen
port may be unplugged; the reading keeps it chosen.

```kachel check
import "kachel/audio"

fn plug_text(p: audio.Port): string
  match p.plug
    audio.Plugged => "plugged in"
    audio.Unplugged => "not plugged in"
    audio.Unknown => "unknown"
  end
end

pub fn main()
  for p in audio.ports(40) do
    print("{p.title}: {plug_text(p)}")
  end
end
```

The errors: `PipeWire is not connected`, `there is no device with the id 7`, `the device 40 has no port 3`.

## Balance

`balance(device)` is the balance of an output or a microphone: -1.0 is all left, 0.0 is even and 1.0 is all right. It is
`None` when the device has no left and no right channel (a mono device). The balance is the ratio of the two sides, each the
cube root of its loudest channel, as a volume is. The left and the right sides are groups of channels: front, side, rear
and their like; other channels (the centre, the LFE, a mono channel) count for neither side.

`set_balance(device, balance)` sets it. A balance outside -1.0 to 1.0 is held to that range, without an error. The side that
is turned down keeps the channels' ratio inside it; the other side keeps its level. Setting a balance at a volume of zero
changes nothing that is sent: it is shown at once and it stays shown, and the next volume that is set keeps it.

```kachel check
import "kachel/audio"

pub fn main()
  match audio.set_balance(40, -0.5)
    Ok(_) => print("balance set")
    Err(reason) => print(reason)
  end
end
```

The errors: `the balance is not a number`, and `the device 50 has no left and right channel` for a mono device.

A volume is the volume of the loudest channel. After a balance, a volume keeps the balance, so a volume of 1.0 on a device
that is balanced to the right reads 1.0 on the right channels and less on the left.

## The device of a stream

`stream_device(stream)` gives the output that a playing stream plays on, or the microphone that a recording one records from,
as it is now; `None` when it has none. `follows_default(stream)` is `true` while no device was chosen for it.
`set_stream_device(stream, device)` chooses one (`Some(id)`), and `None` makes the stream follow the default again. A stream
that listens takes its output from the device it listens to, so its device cannot be set.

```kachel check
import "kachel/audio"

pub fn main()
  let mode = if audio.follows_default(70) then "follows the default" else "is fixed" end
  match audio.stream_device(70)
    Some(d) => print("{d.title}, {mode}")
    None => print("no device, {mode}")
  end
  match audio.set_stream_device(70, None)
    Ok(_) => print("follows the default again")
    Err(reason) => print(reason)
  end
end
```

The errors: `there is no stream with the id 7`, `the stream 70 listens to an output: its device cannot be set`, `the stream 70 plays: it takes an output`, `the stream 71 records: it takes a microphone`.

## Cards, ports, balance and stream devices on the fake

The fake file of `--fake audio=FILE` takes them as well. A card has an `id`, a `name`, a `title` (optional), the active
`profile` (optional, an index) and its `profiles`, each with an `index`, a `name`, a `title` and `available` (default true).
An output or a microphone may name its `card`, and `profiles` (then it is listed only while its card has one of them active),
its `ports` (`index`, `name`, `title`, `plugged` as `"yes"`, `"no"` or `"unknown"`), the chosen `port`, its `balance` (and
`"mono": true` for a device without one). A stream may name its `device`; without one it follows the default. A file that
names an id that does not exist, or a balance outside -1 to 1, is refused with E0513. This is the file of the golden case
`tests/golden/inspect/bar_sound_cards`, which runs the actions below:

```json
{
  "cards": [
    {"id": 30, "name": "headset", "title": "Headset card", "profile": 1,
     "profiles": [{"index": 0, "name": "off", "title": "Off"}, {"index": 1, "name": "analog", "title": "Analog"},
                  {"index": 2, "name": "hfp", "title": "Headset", "available": false}]},
    {"id": 31, "name": "usb", "title": "USB card", "profile": 0,
     "profiles": [{"index": 0, "name": "off", "title": "Off"}, {"index": 1, "name": "pro", "title": "Pro audio"}]}
  ],
  "devices": [
    {"id": 40, "name": "speakers", "title": "Speakers", "volume": 0.4},
    {"id": 41, "name": "headset-out", "title": "Headset", "volume": 0.6, "default": true, "card": 30,
     "ports": [{"index": 0, "name": "analog-output", "title": "Analog output", "plugged": "yes"},
               {"index": 1, "name": "headphones", "title": "Headphones", "plugged": "no"}],
     "port": 0, "balance": 0.5},
    {"id": 44, "name": "usb-out", "title": "USB out", "volume": 0.3, "card": 31, "profiles": [1]},
    {"id": 50, "name": "mic", "title": "Microphone", "input": true, "volume": 0.8, "default": true}
  ],
  "streams": [
    {"id": 70, "app": "Firefox", "binary": "firefox", "icon": "firefox", "volume": 0.5, "device": 40}
  ]
}
```

Each accepted action is one line of the fake log (`--fake-log FILE`, or `fake.log service=audio` in the inspector). The
actions of this section log as:

```
{"AudioPort":{"id":41,"port":1}}
{"AudioProfile":{"card":30,"profile":2}}
{"AudioProfile":{"card":31,"profile":1}}
{"AudioBalance":{"id":41,"balance":-0.5}}
{"AudioStreamDevice":{"id":70,"device":44}}
{"AudioStreamDevice":{"id":70,"device":null}}
```

A balance set by a drag logs at each move and at its release. A stream moved to the next output of the list, where the
outputs are listed by title: from Speakers the next one is USB out.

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

## The spectrum (#355)

`spectrum(bands, rate)` gives the levels of the default output's sound, one per frequency band, as a list of floats from 0.0 to 1.0,
low to high. The bands are spaced evenly in the logarithm of the frequency from 50 Hz to 16 kHz; a band's value is the loudest
level in it, in dB, from -70 dB (0.0) to 0 dB, full scale (1.0). A value rises at once and falls at most 2.0 a second, so that a
visualizer looks calm. `bands` is kept from 4 to 64 and `rate` (the values a second) from 5 to 60; a number outside is held to the
range, and the list has `bands` values, never an empty one. While nothing is known, or PipeWire is away, every value is 0.0.

```kachel check
import "kachel/audio"
import "std/array"

pub fn main()
  let levels = audio.spectrum(24, 30)
  let loudest = array.fold(levels, 0.0, fn(acc, x) if x > acc then x else acc end end)
  print("{len(levels)} bands, loudest {loudest}")
end
```

The stream is measured only while a program reads a spectrum. The reader is the source of the call: its owner, a component, a
binding or a function that is on the screen, and it reads while that owner lives. When the last reader ends, the stream of the
default output goes within a second; without a reader PipeWire has no stream of `kachel` and nothing is computed. A reader with
the same bands and rate at two places is two readers. Kachel's own stream is not listed by `streams()`, and it does not count as
a program that records.

The stream follows the default output: a new default is measured at once, as WirePlumber moves the stream. A silent output gives
zeros and the values come to rest: no new list is sent while every value is 0.0. An output whose device is suspended gives no
samples; after 200 ms without samples the values fall to zero and stay there.

The levels are computed from 2048 samples at 48 kHz, mono, with a Hann window: a tone at a bin's centre of full scale is 1.0, and
a band narrower than a bin takes the level interpolated between the two bins around its centre. The fake of `--fake audio=FILE`
gives the levels of its tones: a `spectrum` list of `{"at_ms": N, "tones": [{"hz": 1000, "level": 0.8}]}`, where each entry
replaces the tones from `at_ms` on, and a band takes the level of the loudest tone in it. This is the file of the golden case
`tests/golden/inspect/audio_spectrum`; its expectations list the bands the tones fall in.

## What is not checked on real hardware

The tests run on the fake and on a private PipeWire without a sound card. Not checked on real hardware: the spectrum of a real output (how it
looks and how smooth it moves), the codec change of a real headset, and the balance of a real surround device.
