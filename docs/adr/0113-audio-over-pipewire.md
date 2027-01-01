# 0113: `kachel/audio` over libpipewire

Date: 2026-12-27 · Status: accepted (decided by the user in the M14 grilling session). The points under "Details" are proposed (decided by
Claude, for review).

## Decision
1. **The service speaks to PipeWire through `libpipewire`** in Rust. It is loaded at the first use of `kachel/audio`: Kachel starts without
   it, and a shell without audio pays nothing.
2. **Scope:** volume and mute of outputs and microphones, the choice of the default output and microphone, and volume and mute per program.
   No level meters, no free routing.
3. **A volume may be set up to 150 %.** The sliders of the example end at 100 %. A higher value from outside is shown as it is.
4. **The example:** a symbol in the bar; the wheel changes the volume, the middle click mutes, a click opens a panel with output, microphone,
   the choice of devices and the programs.

## Details (proposed by Claude, for review)
- A volume in Kachel is the number that `wpctl` and other mixers show (the cubic scale), from 0.0 to 1.5. A change keeps the balance of the channels.
- For a device the volume is set on its route, as WirePlumber does, so that it is remembered. The default device is set
  through the `default` metadata, the same way as `wpctl set-default`.
- PipeWire has its own thread; events reach the loop as from other services. Sets that follow each other fast (a dragged slider) are joined to the
  latest value.
- PipeWire that is missing, ends or returns is followed without a restart. While it is away the lists are empty and an action gives an error.
- Kachel's own streams do not exist, and monitor streams of capture tools are marked, so that a program can leave them out.
- `--fake audio=FILE` gives devices and streams; actions change the fake and are logged. A headless run never touches the real PipeWire by itself.
- How the library is found on NixOS and what it adds to the binary is recorded here.

- A reloaded program that no longer uses `kachel/audio` does not stop the audio thread: the thread stays until the run ends.

### Several Props objects (#294, part E)
A node sends several `Props` objects, one after the other: an adapter lists the Props of its converter (`volume`, `mute`,
`channelVolumes`, `channelMap`, ...) and then those of its follower, such as the ALSA device (`device`, `deviceName`,
`cardName`, `latencyOffsetNsec`, `iec958Codecs`, `params`), which have no volume or mute. The model took each object as the
whole state, so the last one wiped the volume: a real sink showed 100 % and a set could not keep its balance. The rule: each
object replaces only the fields it has (`volume`, `channelVolumes`, `mute`); an object with none of them changes nothing. A
wanted volume ends only with an object that tells the channels (or a `volume` while no channels are known), a wanted mute
only with one that has `mute`. The model tests use the shape of the real card's two objects (`pw-cli enum-params ID Props`).

## Alternatives
- **`wpctl` and `pw-dump` as processes:** no C library, but a process per change, and their output is not a stable interface.
- **The PulseAudio interface:** stable and simple, but a C library too, and further away from devices and routes.

## Built (#287)

Status of the points below: proposed (decided by Claude, for review). Reading only; setting is in "Built (#288)" below.

- **The tests have a PipeWire of their own.** PipeWire and WirePlumber run on the server without root, in a runtime directory of
  their own with three virtual devices (`scripts/private-pipewire.sh`, `scripts/nested-niri.sh --audio`). WirePlumber is started
  when the socket is there; it ends at once otherwise.
- **One source, `listing_raw`,** gives the connection, the devices and the streams; the functions of `audio.kl` filter it.
- **A volume** is the cube root of the first channel's linear volume, as WirePlumber's mixer gives it to `wpctl`. It is not limited.
- **The id and the name:** `id` is PipeWire's and lives as long as the object; `name` (`node.name`) is the one to keep in a file.
- **The properties of a stream** come from the info of its node: the registry leaves out the title, the binary, the icon and the marks
  of a listening stream. The application's name, the binary and the icon fall back to the stream's client, where native PipeWire programs
  give them. Only the clients of streams are bound.
- **`listens`** is true for `stream.monitor` and `stream.capture.sink`. Such a stream stays in the list; the program leaves it out.
- **Following PipeWire:** a round of seven tries with growing pauses (the last after 6.3 s) starts at the first use, when the runtime
  directory changes, and when a connection that held for ten seconds is lost. The last one is needed because the socket of systemd's
  `pipewire.socket` stays when PipeWire restarts. After a round the thread does not wake by itself.
- **The thread is kept over a hot reload;** the new run only adds its listener, so its first value is the current listing.
- **Which backend:** `--fake audio=FILE`; or the real one with `--real audio`, and by itself in a run that is not headless, writes no
  snapshot and has no fake; or none (empty and not connected). A headless run with `--real audio` waits up to 3 s for the first
  connection, so that its first frame has the devices.
- **The library** is opened with `dlopen` by its name, `libpipewire-0.3.so.0`, through the run path of the binary in the Nix package and through
  `LD_LIBRARY_PATH` in the devshell. A library that is missing gives W0026 once, and the shell runs. The interface is declared by hand
  (`audio/ffi.rs`), with its layouts checked at compile time against PipeWire 1.6.12; so the build needs no headers and no bindgen.
- **Measured:** the release binary grows from 53,072,992 to 53,367,112 bytes (0.3 MB, 0.55 %) and does not name libpipewire among its needed
  libraries. The Nix package, run without `LD_LIBRARY_PATH` against the private PipeWire, shows the devices.
- **Open for the user's machine:** real sound cards and real programs; the server has only virtual devices and `pw-cat`.

## Built (#288)

Status of the points below: proposed (decided by Claude, for review).

- **Three actions:** `set_volume(id, volume)`, `set_muted(id, muted)` and `set_default(id)`, each `Result[(), string]`. A volume is limited to
  0.0 to 1.5 without an error, so that `d.volume + 0.05` works at the end of the scale.
- **A set value is read back at once,** also later in the same handler: two turns of the wheel in one frame add up. It is shown until PipeWire
  reports it, or for 500 ms after it was sent; then the listing shows what PipeWire says. Only a value that was sent can be ended by a report:
  before that, the report is a late one of an older set.
- **Joined:** one set is under way at a time, ended by the `done` of a sync; values that come in between replace each other, and the last one is
  sent. The event loop reads the listing as it is now, not the one that waited in the channel.
- **The balance** is the factor of each channel to the first one. At a first channel of zero the last factors are used.
- **Where a volume goes:** to the Route of the device with `save`, when the node names a device and a profile device that has one, as WirePlumber's
  mixer does; else to the Props of the node. The devices of the listed nodes are bound for that.
- **A default** is `default.configured.audio.sink` or `.source` in the `default` metadata; WirePlumber then moves the running streams.
- **The fake** changes at once and writes `AudioVolume`, `AudioMute` and `AudioDefault` to `--fake-log` and `fake.log`.
- **Found:** a virtual device keeps its volume when WirePlumber is started again. That shows nothing about its memory, because the device itself lives on
  in PipeWire.
- **Open for the user's machine:** the Route of a real sound card. The virtual devices have none, so only the choice of the Route and its bytes are
  tested (against `spa_pod_builder` of PipeWire 1.6.12). To check: set a volume, restart the session, and see that it is still there.

## Built (#289): the sound of the sample bar

Status of the points below: proposed (decided by Claude, for review).

- **`examples/bar/sound.kl`:** a speaker with the volume left of the bell, and a panel with the sliders, the devices and the programs that play.
  A step is 5 %. Wheel, keys, sliders and calls end at 100 %; a higher value is shown as it is, and a step up does not pull it down.
- **A slider holds the place of the pointer** while it is dragged; what PipeWire reports meanwhile is shown in the bar, not on the line.
- **The panel is a `Panel`,** as the calendar is, not a `Popup` of the bar: it keeps its surface when PipeWire goes and comes, and it takes the
  keys on every compositor. In the nested niri a grabbing popup of a bar got the keys without a click too; on sway it does not.
- **The calls** `audio raise`, `lower`, `mute`, `mute_microphone` and `set PERCENT` answer the new value or the reason of an error.
- **Not tested:** the line with the error of an action in the panel. The fake refuses nothing that the panel offers.

### What the example had to work around

- A click has no position, and a drag starts 4 px after the press. So a press on the line of a slider sets nothing; only a drag, the wheel or a key does.
- There is no slider element: line, drag, keys and focus ring are about 60 lines of the example.
- `focused` and `hover` replace the whole `paint`, so a symbol that is painted by a shader is repeated in each of them.
- `Text` has no `width`; a fixed width is `min_width` and `max_width`.

## Built (#330): cards, profiles, ports, balance and the device of a stream

Status of the points below: proposed (decided by Claude, for review).

- **The params of a device are read as whole lists.** On each info whose flags of `Route`, `EnumRoute`, `Profile` or `EnumProfile` differ from
  the last flags seen, the four params are read again with a sync; at its `done` the list replaces the old one, an empty list too (a card that is
  off has no Route). Answers of an older sequence are dropped. The flags last seen are kept per device, because SERIAL is a toggle: a change that
  comes during a refresh is read after it.
- **The volume of a node is the volume of its loudest channel**, not of its first one. A balance is the ratio of the loudest channel of each side,
  taken as cube roots as a volume is. A side is a group of channels (front, side, rear and their like); the channels of no side stay as they are.
- **Setting a balance** turns the quieter side down to `(1 - |balance|)` times the louder one's level on the volume scale, with the channels of a side
  keeping their ratio. A volume and a balance that wait together are one set of channel volumes, made from both: the balance first, then scaled to the
  volume. A balance at volume zero sends nothing; it is shown, and the next volume keeps it.
- **The device of a stream** is fixed when the stream has a `target.object` (the object serial of the device, set in the `default` metadata) and
  follows the default when it has none. A wanted device is shown until the links say so, at most 500 ms.
- **A profile that is not available can be chosen.** WirePlumber may then go back to the profile it chose: on the private PipeWire the headset of the
  test card reverted to analog after the set. Kachel shows the profile that PipeWire reports, and a wanted profile is shown for at most 5 s.
- **Cards that are off** are listed with their profiles and no devices; a port can be chosen while it is unplugged.

## Amended for M17 (decided by the user, 2027-01-01)
`kachel/audio` gives the spectrum of what the default output plays, as levels per frequency band, for a visualizer. It is measured only while a program
reads it. The alternative was `cava` as a helper program. Number and range of the bands and the rate are decided in the ticket.

## Built (#355): the spectrum

Status of the points below: proposed (decided by Claude, for review).

- **`spectrum(bands, rate)`** in `kachel/audio`: `bands` values from 0.0 to 1.0, low to high, with `bands` held to 4 to 64 and `rate` to 5 to 60 in
  the package. Each call site with its arguments is one reader (a source, as `idle.longer_than`). Zeros while nothing is known.
- **The transform** (`audio/spectrum.rs`, no new crate): 2048 samples at 48 kHz, mono, Hann window, an own radix-2 FFT. The bands are spaced
  evenly in the logarithm from 50 Hz to 16 kHz; a value is the loudest bin of its band in dB, from -70 dB (0.0) to 0 dB (1.0), linear in dB. A band
  with no bin centre takes the level interpolated at its centre. A fall is at most 2.0 a second, a rise is at once.
- **One capture stream** of libpipewire (`audio/capture.rs`) on the thread: `stream.capture.sink = true`, `node.passive = true`, `node.name =
  kachel-spectrum`, format F32 at 48 kHz, with the realtime flag. Its callback copies the samples, as their mono mean, into an atomic ring buffer and
  does nothing else. It exists while a reader exists and goes within one turn of the loop after the last one. Its buffers are not given back by a
  lock; the loop reads the ring and sends the values of the due readers. A reader whose values are all zero and were sent as zero gets no frame.
  The own stream is left out of the streams by its node name together with the process id of the run (`model.rs`), not by the name alone.
- **A suspended output** gives no buffers: after 200 ms without samples the values fall to zero.
- **A reader ends** with its owner: the source's scope (a component, a binding) releases it, and a reload's generation drops its readers.
- **The fake:** `--fake audio=FILE` takes `"spectrum": [{"at_ms": N, "tones": [{"hz": H, "level": L}]}]`; each entry is a script event from `at_ms`
  on, and a band takes the level of the loudest tone in it.
- **The bar:** `examples/bar/sound.kl` shows 24 thin bars in the sound panel. The reader belongs to the panel's component, so it is read only
  while the panel is open.
- **The PipeWire test of the private PipeWire (#355)** repaired: WirePlumber is found in `/proc`, not by `pgrep`, which the devshell lacks.

### Measured cost (#355)

A release build of `kachel` (`run --headless --real audio`) against the private PipeWire, with a 1 kHz tone playing, for 30 s each, as CPU time
(user and system) of the process, measured with `q.py --alone`. Program without a reader: 0.015 s (0.008 user, 0.007 system). Program with
`audio.spectrum(24, 30)` read in 24 bars: 0.245 s (0.169 user, 0.076 system), about 0.8 % of one core. One run each; the bars were not shown on a
real output. An earlier run under load, not alone, gave 0.330 s.
