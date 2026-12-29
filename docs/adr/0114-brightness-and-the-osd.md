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

## Built (#290): the OSD, and `click_through` of a `Panel`

Status of the points below: proposed (decided by Claude, for review).

- **`click_through: bool` is a new prop of `Panel`,** `false` by default. A layer surface takes the pointer on its whole area, so an OSD would swallow
  the clicks on what is below it. With `true` the surface has an empty input region, and headless no node of it is hit. It can change while the panel is
  open. It is an explicit prop: that a panel happens to have no handler does not make it one that clicks pass through.
- **`examples/bar/osd.kl`** compares device, whole percent and mute of the default output and of the default microphone with the last reading. Only a
  difference on the same device shows the OSD. So the start, a new default device and a PipeWire that returns show none, without a case of their own.
- **A key at the limit shows nothing,** since the value does not change. This follows from point 2 of the decision.
- **The same device with another port** (headphones plugged into the same sound card) can change its volume; that is a change of the value and shows the OSD.
- **Opening the audio panel** ends a shown OSD for good. The open state is one for the shell (`sound_open_on`), so at most one audio panel is open.
- **Over 100 %** the track is full and in the urgent colour, and the label gives the true value. Muted, the label says "Muted".
- **Hidden** there is no surface, no timer and no frame.

### What the example had to work around

- `time.after` cannot be cancelled: a counter tells the newest timer from the older ones.
- `shell.on_change` gives the new value only, so the program keeps the last one itself.
