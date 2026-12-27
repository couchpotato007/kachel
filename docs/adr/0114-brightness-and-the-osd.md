# 0114: `kachel/brightness`, and an OSD that follows values

Date: 2026-12-27 · Status: accepted (decided by the user in the M14 grilling session). The points under "Details" are proposed (decided by
Claude, for review).

## Decision
1. **The OSD is program code** in `examples/bar`. It shows volume, microphone and brightness on the focused output.
2. **It follows the value, not the key.** Whoever makes the change, `wpctl`, another mixer or the bar, the OSD appears.
3. **`kachel/brightness` is built in** for the displays that the kernel lists as a backlight. It sets the value through logind, so it needs no root and
   no helper program. External monitors (DDC/CI) are not part of it.
4. **Keys:** the documented niri configuration uses `wpctl` for the volume, which also works without a shell, and `kachel call` (ADR 0111) for the
   brightness.

## Details (proposed by Claude, for review)
- The first value after the start, a new default device and a PipeWire that returns show no OSD. While the audio panel is open there is none either.
- The OSD goes 1.5 s after the last change, takes no input and no focus, and one surface serves all three values.
- Changes of the backlight are read from the kernel's events, without polling. The value is a part of the maximum, from 0.0 to 1.0; the example does not go
  below 1 %, so that a screen never gets dark by a key.
- logind is called with `SetBrightness` over the system bus of `kachel/dbus`.
- `--fake brightness=FILE` for headless runs. The server has no backlight, so the real one is checked by the user at the end.
