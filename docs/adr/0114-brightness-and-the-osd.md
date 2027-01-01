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

## Built (#291): `kachel/brightness`, and the brightness in the sample bar

Status of the points below: proposed (decided by Claude, for review).

- **The package** has `displays()`, `display()` and `set(name, value, callback)`. `set` has a callback, unlike the actions of `kachel/audio`, since only
  logind's answer tells whether it was allowed. All errors reach the callback; none is a panic.
- **One panel can be listed twice.** The order is firmware, platform, raw, as the kernel's documentation prefers them, and `display()` is the first.
- **Changes are followed** over a netlink socket of the kernel's uevents in the event loop: no thread, no timer. A socket that cannot open is W0027; the
  values are then read at the first use and after each set.
- **A reading right after `set` gives the value asked for,** so a held key adds up. While sets are open, events do not overwrite it; the last answer reads
  the kernel's value again, which also takes a refused value back.
- **`levels` is part of a display,** because some have only a few. The sample bar moves at least one level per call and never goes below one level or 1 %,
  whichever is higher.
- **The call answers before logind does.** So a refusal is a line of the program log and not the answer of `kachel call`.
- **While the audio panel is open** the brightness shows no OSD either, as for the other two kinds.
- **Tested with stand-ins:** a directory in place of `/sys/class/backlight` (`KACHEL_BACKLIGHT_DIR`), a socket pair for the events, and a small logind on a
  private bus. The server has no backlight: the real events and the real logind are on the user's list.

## Amended for M17 (decided by the user, 2027-01-01)
- **External monitors join the list** (DDC/CI), which changes point 3.
- **The interface changes:** the callback of `set` gives a `Problem` with a `Kind`, as the services of ADR 0121 do, and a display names its niri output
  in `output`.
- **The output is found by the connector** (proposed by Claude, for review): the kernel links each connector to its DDC bus. The EDID is not used for it,
  since one of the user's monitors gives only a placeholder as its serial number.

## Built (#349): `Problem` and the output of a display

Status of the points below: proposed (decided by Claude, for review).

- **`set` gives a `Problem`,** `{kind, text}`, as ADR 0121 says. The kinds are `Missing`, `NotAllowed`, `TimedOut` and `Refused` (from `dbus.failure` for
  logind's answer), and `NoDisplay` (no display has the name) and `Invalid` (NaN). The texts are those of #291. A fake refusal (`refuse`) is `Refused`.
  The callback still runs exactly once. No new diagnostic code: a failed set is an answer, not a warning.
- **No `start` and no `available`.** Reading is a native source that the first reader opens, and the list is empty without a backlight. Nothing needs a start
  before a read, so the pattern of ADR 0121 does not apply to this package: a program that asks for the displays gets the list, and an empty list says there is none.
- **`output` is the connector** as niri names it (`eDP-1`), `None` when it is not known. A display's `device` link points at its connector's directory
  (`cardN-CONNECTOR`), and that gives the name. A display without such a link (an ACPI or platform backlight) takes the one internal panel
  (`eDP-`, `LVDS-`, `DSI-`) of `/sys/class/drm` when exactly one of them is connected. Two panels, or none, give `None`. The EDID is not read.
- **The stand-in for the tests is a second variable,** `KACHEL_DRM_DIR`, beside `KACHEL_BACKLIGHT_DIR`; both default to the kernel's directories. The CLI tests of
  the real backlight set both, so that no test reads the host's connectors.
- **The fake:** a display may have `output`; absent is `None`, an empty text is E0513. An existing fake file stays valid.
- **The demo:** the sample bar's control panel heading reads "Brightness on eDP-1" when there are two displays and the first one has an output. With one
  display nothing changes, and the OSD is unchanged.
- **Not in this ticket:** external monitors (DDC/CI, #350). `TimedOut` has no test, since it needs a logind that does not answer within 10 s.

