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

## Built (#350): external monitors over DDC/CI

Status of the points below: proposed (decided by Claude, for review).

- **The list.** `displays()` gets the external monitors after the backlights, sorted by connector. A monitor has `name` `ddc:CONNECTOR` (`ddc:DP-1`),
  `output` the connector, `levels` the maximum that the monitor tells (VCP 0x10) and `value` its level over it. Two monitors of one model are told apart by the connector.
- **The bus.** For each connected connector that is not internal: the directories `i2c-N` below it, then the target of its `ddc` link; the first that answers is kept.
  On DisplayPort the directory is the bus over the AUX channel, and amdgpu points the link at the plain bus (`amdgpu_dm.c`, `drm_connector_init_with_ddc`), where only an
  HDMI or DVI monitor on a passive adapter answers. Two cards whose connectors have the same name (`DP-1` on both) are one display; niri names them alike too. The device is
  `/dev/i2c-N` (`KACHEL_I2C_DIR` replaces `/dev` for the tests). The EDID is never read.
- **The protocol** (`brightness/ddc.rs`): `I2C_SLAVE` 0x37; a get writes `51 82 01 10 CHK`, waits 40 ms, and reads eleven bytes (the checksum from 0x50, the
  result code, the maximum and the current value); a set writes `51 84 03 10 HI LO CHK` and pauses 50 ms. Requests are checked from 0x6E. A get and a set are tried three times.
  The bus is a trait, so the protocol is tested against a stand-in: answers, a wrong checksum, silence, "unsupported", a slow monitor.
- **One worker per monitor** (`brightness/monitors.rs`): its reads and writes run one after the other, so a slow monitor blocks neither the loop, nor the
  slider, nor another monitor. A real monitor's worker is a thread on the bus. The fake's worker has no thread: its jobs are timers of the event loop under the fake clock
  (`Action::MonitorTick`), each done `delay_ms` after the one before, so the golden cases of slow and silent monitors are exact. Both kinds share the joining code.
  A write is joined to the latest value: the one in flight ends, then only the newest is sent. Each caller of `set` is answered by the write that
  carries its value or a newer one (an overtaken value gets the result of the write that overtook it). Each callback runs exactly once. A worker ends when its monitor leaves.
  A callback of a set that is answered at once (a zero-delay fake) runs on the next turn of the loop, as a real answer does.
- **When a monitor is read** (decided by Claude, for review): at the first reader, when the kernel reports a change of the DRM connectors (the uevent socket, subsystem `drm`;
  the events of one second are joined, since a monitor needs time after it was plugged in), and after a failed write. Never at intervals.
  **Consequence:** a change made with the monitor's own buttons is not seen until the next of these. A monitor that left the list because it slept comes back with the next change of the
  connectors, not by itself.
- **No answer:** a monitor that is asleep, silent or has no DDC/CI is not in the list (or leaves it after a failed write), and an open `set` is answered with
  `TimedOut` and the text `the monitor does not answer`. No panic, no blocking.
- **Amended by the review (#356), proposed:** a monitor that misses a read is not removed: it is read again 2 s, 10 s and 60 s after
  the miss (the delays from one miss to the next, on the loop's timers), then not again until a new DRM event (`sync`), which starts
  the reads again. A monitor whose worker cannot start is a miss at once. A level is kept within 0 to the monitor's maximum. The fake's
  `silent` is a count of the reads that fail first (`true` is every read). Not done: a wake from sleep (`PrepareForSleep`) is not
  followed; the DRM events are the only new chance.
- **The rights:** `external(): External` with `Unknown` (this run has not looked: a headless run without `--real brightness` and without a fake), `Ready` (also when no
  external monitor is connected), `NoBus` (a monitor is connected and has no `/dev/i2c-*`, the kernel module `i2c-dev` is not loaded) and `NoAccess` (the device may not be opened; it is not named `NotAllowed`, because `Kind` has that variant and a bare name in `kachel/brightness` would be ambiguous: E0213).
  The guide says what to do. No diagnostic code: the state is the answer, and the run does not warn about it.
- **The fake:** a display may be `"type": "ddc"` with `output` (its name is `ddc:` and the output), `delay_ms` (the time of each transaction), and `silent`.
  The top-level `external` gives the state of the rights (`ready`, `nobus`, `noaccess`, `unknown`). Its monitors speak the same frames as the real bus. An existing fake file stays valid.
  **Reload** (`--fake` and a new listing from the file): the fake levels are kept; a job that waits in the old run is not answered by the new one, as a logind request is not
  (its caller gets `TimedOut` when its monitor leaves, and is never left waiting forever).
- **The headless run** opens no device and reads no connector unless `--real brightness` names them.
- **What `displays()` lists:** a real monitor is listed only once its first read has answered (a monitor that is slow at its first read is not in the list until then; the
  program does not wait for it). A fake monitor with `delay_ms` is listed after that delay.
- **The demo:** the sample bar's slider, its keys and its control panel act on the display whose output is the focused output of niri (the focused workspace's output),
  else on the first display. With one display nothing changes.
- **Tests:** the protocol and the join are unit-tested on the stand-in bus; the golden case `inspect/brightness_external` covers a quick, a slow and a silent fake monitor
  with an unplug of a monitor with an open set (`TimedOut`), and `inspect/bar_control_external` the control panel's line on `ddc:DP-1`.
- **Not checked:** a real DDC monitor, real permissions of `/dev/i2c-*`, and a slow real monitor. The join and the silence are tested on the stand-in bus.
