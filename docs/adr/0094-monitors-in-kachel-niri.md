# 0094: Monitors in `kachel/niri`

Date: 2026-12-24 · Status: accepted (decided by the user in the M11 grilling session). The points under "Details" are proposed
(decided by Claude, for review). Amends ADR 0027 (sources and actions) and 0029 (when the outputs are read).

## Context
A shell can list the active outputs, but not the monitors that are turned off, nor the modes, and it can change nothing. niri changes
a monitor at runtime through its IPC (`Request::Output`): on, off, mode, scale, transform, position and VRR. Such a change is temporary:
niri forgets it when the `output` part of its configuration changes. This answers the open question of SPEC 14.

## Decision
1. **Kachel gives the base only** (ADR 0089): a source of the monitors and an action that changes one. Monitor profiles, the question
   "keep this?", the arrangement editor and the files for niri are program code in `examples/bar`.
2. **A monitor is not an output.** `niri.monitors` lists the connected devices, also those turned off. `niri.outputs` stays as it is, so
   that `shell.each_output` never sees a monitor without an area.
3. **Only modes the monitor reports** can be set. Custom modes and modelines are left out: niri warns that they may damage the device.

## Details (proposed by Claude, for review)
- A monitor has its connector name, make, model, serial number, physical size, modes (width, height, refresh rate, preferred), the current
  mode, whether VRR is supported and on, and its output (position, logical size, scale, transform) or `None` when it is off.
- One action takes the connector name, a list of changes and a callback with a `Result`. niri takes one property per request, so the
  changes are sent in order, and the first refusal ends the list. What was applied before it stays.
- Mode, scale and position can also be set to automatic.
- `Ok` means that niri accepted the change, not that the picture is there. The program sees the result in `niri.monitors`.
- niri has no event for outputs. They are read again when the workspaces change (as before), after an own change, after niri loaded
  its configuration, and when the Wayland connection reports a change of an output. The ticket checks on niri which cases remain, such
  as plugging in a monitor that is configured as off.
- The fake niri applies the changes, places outputs as niri does, and can plug and unplug monitors at a scripted time. Each change is a
  line in the fake log.


### Settled in #235
- The types are `Monitor`, `Mode`, `Size`, `Area` and the enum `Transform` of `kachel/niri`. The refresh rate is in Hz (niri: mHz), the
  physical size in millimeters. `current_mode` is the mode itself, not its index; `None` when the monitor is off or niri names no mode.
- On Wayland the shell knows the outputs from the compositor (ADR 0032), so niri's answer replaces only the monitors there. It is then
  asked only when the program reads `niri.monitors`; other shells send no request more than before.
- One request for the outputs runs at a time. A change that comes meanwhile is asked for afterwards, so the last answer is never older
  than the last change.
- A script entry of the fake has one of the keys `event`, `plug` (an output in niri's JSON shape; the same name replaces it) and
  `unplug` (a name; one that is not connected is W0003).
- Still to be checked on niri by the user: which changes are not noticed, in particular a monitor plugged in that is configured as off,
  and whether niri's answer is already new when it reports a loaded configuration.

### Settled in #236
- `niri.change_monitor(NAME, [Change], callback)`, with the enum `Change` of `kachel/niri`. The errors are values in the callback, without
  a diagnostic code, as those of `std/fs` and `std/proc`. All texts begin with `niri: `. In a binding or a `derived` it is E0510.
- niri 26.04 takes some changes that it does not carry out, so they are refused before niri is asked: a monitor that is not connected
  (niri keeps the change for later), a mode the monitor does not report (niri uses the preferred one), VRR on a monitor without it, a
  scale outside 0.1 to 10 (niri clamps it), and a position out of range.
- The refusal of a change in a list comes at its turn: the changes before it are applied and stay.
- The calls of a program run one after another, each with all its changes.
- niri answers before it applies a change. `niri.monitors` is read 100 ms and 1 s after the last change of a call, and 100 ms after a
  loaded configuration (changes the point of #235). The user checks on niri whether a mode and VRR show up by then.
- The fake follows niri 26.04. The logical size is the mode, turned by the transform and divided by the scale; a scale is a multiple of
  1/120. The place it takes is rounded up, the size it reports is cut. After each change all monitors are placed again: those with a
  position first, then the others, each group by make, model, serial number and connector. One without a position, or whose position
  overlaps a monitor placed before it, goes to the right of all placed ones at y 0. The positions in the fake file count as configured.
- The automatic mode is the preferred one with the highest refresh rate, else the first. The automatic scale comes from the pixel
  density, as on niri; it is 1 without a physical size.
- The fake does not move workspaces when a monitor is turned off. A refused change is no line in its log.

### Checked in #244 on niri 26.04
niri ran nested in a headless sway, with one output. A change of the scale is in `niri.monitors` and on the screen within 0.3 s, an unconfirmed one goes back
after 15 s, and a confirmed one is there after a restart of niri without the shell. Not checked, because this niri has one output without modes: two monitors,
a mode, VRR, plugging in and out, and whether a monitor that is configured as off is noticed when it is plugged in.
The user then tested these on their own niri with two monitors (2026-12-25) and confirmed that all of it works.

### Settled in #238
- `"refuse": {"DP-2": "REASON"}` in the file of the fake makes it refuse the changes of a monitor, so that a shell can be tested on it.
- The editor is a panel of `examples/bar` (`arrange.kl`), opened with a click on a monitor's name in the bar. The geometry and the
  requests are the package `examples/bar/monitors`. A box that is let go goes to the nearest free edge, and to a common line of two
  monitors within 8 pixels of the editor; a frame shows the place during the drag. A monitor that lost its neighbour follows.
- Two monitors share at least 100 logical pixels of an edge, so that the pointer finds the way. The top left corner of the whole
  arrangement is 0, 0.
- niri has no change of several monitors at once, so every monitor gets its position in a call of its own. The editor shows the wanted
  arrangement until niri reports it, and the real one after a refusal.

### Settled in #239
- The countdown is `examples/bar/monitors/monitors.kl`. The settings of all monitors before the first unconfirmed change are kept; Go back,
  Escape, a click beside the editor and the end of the 15 seconds set all of them again, those that are on first. A refusal sets them
  again too, because the changes before it are done.
- The question is a row of the editor. When the monitor with the editor goes, the editor opens on the first one that is on.
- A change of the connected monitors drops the unconfirmed change and sets nothing. The example needed a way to react to that, which is
  `shell.on_change` (ADR 0098).

### Settled in #250 (M12, proposed by Claude, for review)
- The editor is a window of `shell.window` (ADR 0099), no longer a panel of the bar that was clicked. It stays when any monitor goes, so
  it no longer moves to another bar. A click on a monitor while it is open selects that monitor.
- Closing the window sets an unconfirmed change back, as Escape does. The countdown is package state and runs without the window.
- The boxes get what the settings leave of the window. The scale of the drawing does not follow the window: a component cannot read its own
  size. The drawing keeps room for one more monitor on each side, so a smaller window first cuts off only that.

### Settled in #240
- The settings of the selected monitor are below the boxes (`examples/bar/monitors/settings.kl`). A change of the mode, scale or transform
  sends the new positions of all monitors too, so that no overlap and no gap stays: what is on the right of a monitor or below it keeps
  its distance.
- A monitor that is turned on is placed by niri (`AutoPosition`), because its size is not known before.
- Built-in is a connector that begins with `eDP`, `LVDS` or `DSI`. niri does not say it.

## Alternatives
- The protocol wlr-output-management: independent of niri, but a second connection for what the IPC already offers.
- Disabled monitors in `niri.outputs`: every bar would have to filter them.
- A profile service like kanshi: what a program can write is not built in.
