# Control center

The example shell `examples/bar` has a control center: a click on the button in the bar (before the clock) opens a panel
with the battery, the Wi-Fi, the power profile, the sound, the brightness and the session actions (#300, #301). It is program
code, in `examples/bar/control.kl` and `examples/bar/slider.kl`; it reads the packages that the bar already uses and changes
nothing in Kachel.

## What it shows

- The battery row (only when the battery service is there): the percentage and the time left, and the state.
- Two tiles: "Do not disturb" (a toggle) and "Power" with the active profile. The part with the arrow opens the page of
  the profiles: "Back" goes back to the tiles, and a click on a profile makes it the active one.
- The Wi-Fi tile (#301), between "Do not disturb" and "Power": "Wi-Fi" with the network it is connected to, lit while the radio
  is on; a click switches the radio. Its arrow opens the network page. A machine with NetworkManager but no Wi-Fi adapter shows a
  "Network" tile with the cable instead. Without NetworkManager there is no such tile.
- The network page (#301): a Wi-Fi switch in its header; the networks in range, with their bars, a lock when secured, and at the
  right "Connected", "Joining" or "Not supported" (an enterprise network that is not saved). A click on a network that is saved and
  not connected connects it. A saved network has a "..." that opens its line: "Disconnect" (when it is connected) and "Forget",
  which asks first. Below the list, the saved VPNs with "On", "Joining" or "Off"; a click switches one. The problem of the last
  action is shown below its row, and a problem whose row is gone at the end of the page. The page scans every 15 seconds while
  it is open. "No Wi-Fi adapter", "Blocked by a switch", "Wi-Fi is off" and "No networks found" replace the list when they apply.
- The network button in the bar (#301), between the sound and the battery: the Wi-Fi bars (four, the lit ones are the strength),
  a plug for a cable, a slash when offline; while joining no bar is lit. A click opens the network page.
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

Tab reaches the tiles, the sliders and the buttons of the panel in turn; on the network page, the rows, their "..." and
the switch, and the VPNs. Return presses the focused one. Left and
Right step a focused slider. Escape takes back a waiting question first, then goes back from the page of the profiles, and
then closes the panel. No node has the focus when the panel opens.

## Where it is

- The button and the panel: `examples/bar/control.kl`; the slider of the sound and of the brightness: `examples/bar/slider.kl`.
- The panel closes when another panel of the bar opens (the sound, the history, the launcher or the clipboard), and the
  on-screen display is not shown while it is open.
- The power actions are the package `power` (see `docs/guides/power.md`); the network is the package `network` (see
  `docs/guides/network.md`); the brightness is `kachel/brightness` (see `docs/guides/brightness.md`); the sound is
  `kachel/audio` (see `docs/guides/audio.md`).

## Trying it

The golden cases run the panel on fake services: `tests/golden/inspect/bar_control` (the full panel),
`bar_control_bare` (no battery, no PipeWire, no backlight, no profile) and `bar_control_refused` (a refused brightness and
a refused restart). The Wi-Fi tile and the network page are in `inspect/bar_network` and `inspect/bar_network_bare`.

```sh
kachel run --headless --fake time=tests/golden/inspect/bar_control/clock.json --fake niri=tests/golden/inspect/bar_control/niri.json \
  --fake dbus=tests/golden/inspect/bar_control/dbus.json --fake audio=tests/golden/inspect/bar_control/audio.json \
  --fake brightness=tests/golden/inspect/bar_control/brightness.json examples/bar
```

Then `kachel call control toggle` opens and closes the panel. Its button "Settings", below the session actions, closes the panel
and opens the settings window (`docs/guides/settings.md`). The nested niri test
`the_control_center_opens_and_closes_on_a_nested_niri` (`crates/kachel-cli/tests/nested_niri.rs`) does the same on a niri of its own.
