# 0113: `kachel/audio` over libpipewire

Date: 2026-12-27 · Status: accepted (decided by the user in the M14 grilling session). The points under "Details" are proposed (decided by
Claude, for review).

## Decision
1. **The service speaks to PipeWire through `libpipewire`** in Rust. It is loaded at the first use of `kachel/audio`: Kachel starts without
   it, and a shell without audio pays nothing.
2. **Scope:** volume and mute of outputs and microphones, the choice of the default output and microphone, and volume and mute per program.
   No device profiles, no level meters, no free routing.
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

## Alternatives
- **`wpctl` and `pw-dump` as processes:** no C library, but a process per change, and their output is not a stable interface.
- **The PulseAudio interface:** stable and simple, but a C library too, and further away from devices and routes.
