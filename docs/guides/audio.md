# Sound (`kachel/audio`)

`kachel/audio` lists the outputs and the microphones of PipeWire, their defaults and volumes, and the streams of the
applications (ADR 0113, #287). The reading is native and runs on a thread of its own; the list follows PipeWire while the
shell runs. While PipeWire is away the lists are empty and `connected()` is `false`. This package only reads: setting a
volume or a default comes with #288.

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

## What is not there

Setting a volume, a mute or a default, and the `--fake-log` of the audio calls, come with #288.
