# Control center

The example shell `examples/bar` has a control center: a click on the button in the bar (before the clock) opens a panel
with the battery, the power profile, the sound, the brightness and the session actions (#300). It is program code, in
`examples/bar/control.kl` and `examples/bar/slider.kl`; it reads the packages that the bar already uses and changes nothing
in Kachel.

## What it shows

- The battery row (only when the battery service is there): the percentage and the time left, and the state.
- Two tiles: "Do not disturb" (a toggle) and "Power" with the active profile. The part with the arrow opens the page of
  the profiles: "Back" goes back to the tiles, and a click on a profile makes it the active one.
- The sound and the brightness as sliders: a click or a drag on the line sets the value, a wheel steps it, and the value
  follows changes from outside. Without PipeWire the sound says so in place of its slider; without a backlight the
  brightness row is not there.
- The session actions: "Suspend", "Log out", "Restart" and "Power off".

## The session actions

"Suspend" acts at the first click. "Log out", "Restart" and "Power off" first ask: the label says "Sure?" in the urgent
colour, and a second click within four seconds runs the action. A question that is not answered is taken back after four
seconds. A refusal of the service (logind, or `niri msg` for "Log out") is shown in the panel in the urgent colour, and
when the panel is closed it is one line in the program log.

The second click of "Log out" runs `niri msg action quit`, which ends the session. It is tested in a Rust test with a
stand-in `niri` (`crates/kachel-cli/tests/power.rs`); the golden cases press it once only.

## Keys

Tab reaches the tiles, the sliders and the buttons of the panel in turn; Return presses the focused one. Left and
Right step a focused slider. Escape takes back a waiting question first, then goes back from the page of the profiles, and
then closes the panel. No node has the focus when the panel opens.

## Where it is

- The button and the panel: `examples/bar/control.kl`; the slider of the sound and of the brightness: `examples/bar/slider.kl`.
- The panel closes when another panel of the bar opens (the sound, the history, the launcher or the clipboard), and the
  on-screen display is not shown while it is open.
- The power actions are the package `power` (see `docs/guides/power.md`); the brightness is `kachel/brightness` (see
  `docs/guides/brightness.md`); the sound is `kachel/audio` (see `docs/guides/audio.md`).

## Trying it

The golden cases run the panel on fake services: `tests/golden/inspect/bar_control` (the full panel),
`bar_control_bare` (no battery, no PipeWire, no backlight, no profile) and `bar_control_refused` (a refused brightness and
a refused restart).

```sh
kachel run --headless --fake time=tests/golden/inspect/bar_control/clock.json --fake niri=tests/golden/inspect/bar_control/niri.json \
  --fake dbus=tests/golden/inspect/bar_control/dbus.json --fake audio=tests/golden/inspect/bar_control/audio.json \
  --fake brightness=tests/golden/inspect/bar_control/brightness.json examples/bar
```

Then `kachel call control toggle` opens and closes the panel. The nested niri test
`the_control_center_opens_and_closes_on_a_nested_niri` (`crates/kachel-cli/tests/nested_niri.rs`) does the same on a niri of its own.
