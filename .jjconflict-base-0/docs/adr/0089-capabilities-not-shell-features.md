# 0089: Kachel ships capabilities, not finished shell features

Date: 2026-12-24 · Status: accepted (decided by the user in the M10 grilling session). Amended on 2026-12-26 by
the user in the M13 grilling session ("Amended for M13"): point 1 was too strict. Amended on 2026-12-29 by the user in the M15 grilling
session ("Amended for M15"), and on 2026-12-31 in the M16 grilling session (ADR 0121).

## Context
M10 was planned as "Theming": palettes from the wallpaper as a reactive source, and theme templates. The first draft had a theme
service, a bundled Catppuccin theme, a remembered choice and a built-in cross-fade. The user refused the bundled theme and the
cross-fade: Quickshell and AGS do not ship such things either, and what matters is that they can be written in the language.

## Decision
1. **What a program can write in Kachel is not built in.** Themes, pickers, remembered choices and transitions are program code.
2. **Where a program cannot write it, the missing capability is added in its general form**, not as the feature that needed it.
3. **Built in is what the language cannot reach or do well:** connections to the system (ADR 0008), decoding, GPU work, heavy computation.
4. **The examples are the proof.** A milestone's demo is written in Kachel alone; what it had to work around is a finding.

## Amended for M13
Kachel comes with sane defaults, as Odin does with its `core` and `vendor` packages. That a program *could* write something in Kachel is
no longer a reason to leave it out. The line is now:
- **Built in is what almost every shell needs and almost every shell does the same way:** connections, protocols and their logic, with
  defaults that a program can change. Examples: `kachel/notifications`, `kachel/media`, `kachel/tray`, `kachel/icons`. They are written in
  Kachel where that is possible, so that they can be read and copied.
- **Not built in is what is seen or is a matter of taste:** finished toasts, a tray widget, themes, animations, layouts. The examples show
  them.

Points 2 to 4 stay as they are.

## Amended for M15
- **A service that a program can write over `kachel/dbus` starts as a package of the example.** NetworkManager, BlueZ, UPower and the power profiles are
  packages in `examples/bar`, not `kachel/network`, `kachel/bluetooth` and `kachel/power`. A package moves into Kachel when a second shell
  would have to copy it. Notifications, media and the tray stay built in.
- **What the services need and the language cannot do becomes a general capability** (point 2): ADR 0116, 0117 and 0118.
- **No plugin system.** A shell is code; a foreign widget is a package that is imported, and a hot reload brings it in. The registry of entry
  kinds that SPEC 12 planned is dropped.
- **No settings system.** The planned TOML file with a second file of overrides is dropped. A program keeps a `serde` record as JSON with
  `std/fs`; `examples/bar` shows it with a window.

## Amended for M16
The validation shell (ADR 0123) is the second shell, so network, Bluetooth and power are built in, and so is the file of a program's own
settings: ADR 0121. The rule itself stays.

## Amended for M17
The file of a program's own settings is built in: `kachel/settings` (ADR 0121, point 6, #340) reads, checks, follows and writes a
program's settings file and keeps the last good values of a broken one. The rule stays for a program that wants its own file: fields,
setters and windows are the program's code. "Built (#340)" in ADR 0121 says how.

## Consequences
- The theme service became package state (ADR 0090), the remembered choice became `std/fs` (ADR 0093).
- M10 has no templates for other programs. A program can write a file itself. Writing niri's KDL is part of M11, where the
  `output` blocks need it too, also for a `config.kdl` that Nix manages.
- Users write a little more code, and agents have examples to copy from.

## Built (#228)
- The theme is the package `examples/bar/theme` (the choice as package state, `theme.colors` with names of its own,
  `theme.glide`); Catppuccin is `examples/bar/catppuccin` (four flavors, eight accents, Latte for light), a Material
  scheme comes from one seed.
- The bar switches with `theme-source` and `theme-dark`; the bar, the calendar, the tooltips and the wallpaper glide
  over 300 ms.
- Cases: `inspect/bar_theme` (switch, glide, record strip, monotone numbers), `test/bar_theme` (contrast and calendar
  tests).

## Built (#230)
- The choice is remembered in `~/.local/state/kachel-bar/theme.json` and `wallpaper.json`, read before the first frame; a
  file that cannot be used gives the default theme or no picture, with a note on stdout.
- Cases: `inspect/bar_remembered`, `_gone` and `_broken`; the Rust tests `the_remembered_choice_survives_a_restart` and
  `the_remembered_files_that_cannot_be_used_are_named`, and `a_running_shell_prints_its_lines_at_once` (#230).

## Built (#299)
- The package `examples/bar/power` reads UPower and the power profiles over `kachel/dbus` and acts through logind; `battery.kl` shows
  the battery. Nothing was added to Kachel. Cases: `inspect/bar_power`, `test/bar_power`, the Rust tests in
  `crates/kachel-cli/tests/power.rs`; the guide is `docs/guides/power.md`.
- What the example had to work around:
  - Reading a property does not start its service, so `power.start` sends each service a `Ping`, which does.
  - `kachel/niri` has no action to end the session: `log_out` runs `niri msg action quit` with `std/proc`. There is no fake for processes, so
    this is tested with a stand-in `niri` on `PATH`.
  - A program has no function to show a notification of its own: the warning is a `Notify` call that the shell answers itself. The fake
    D-Bus does not deliver such a call.
  - The fake D-Bus applies each `set` of a property as a change of its own, where a service announces several at once. Its file has the
    property that decides (the state of the battery) last.
- Decided by Claude, for review: the warnings come at 20 % and 10 %, and the calls `kachel call power ...` act without a question.

## Built (#300)
- The control center is program code in `examples/bar/control.kl` and `slider.kl`. Nothing was added to Kachel. Its guide is
  `docs/guides/control.md`; cases: `inspect/bar_control`, `_bare`, `_refused`, the Rust test in `crates/kachel-cli/tests/power.rs`
  (the second click of "Log out" with a stand-in `niri`), and the nested niri test `the_control_center_opens_and_closes_on_a_nested_niri`.
- Decided by Claude, for review: a session action that ends the session (Log out, Restart, Power off) asks first, with a question
  that is taken back after 4 s; Suspend acts at once. Escape takes back a question, then the page, then closes the panel.
  The brightness never goes to 0 (1 % is the floor, as `kachel call brightness` keeps it).
- Worked around: a component takes no children, so a tile gets its action and its page as function properties (`open` is an
  `Option` of a function) and each page is written out in `ControlPanel`; a program cannot set the focus, so the panel's own
  `on_key` handles Escape, which also works without a focused node.
- Finding: a panel opened by `kachel call control toggle` or by a click has no focused node at first; the first Tab
  reaches the first tile (golden `inspect/bar_control`, nested niri test).

## Built (#301)
- The network is the package `examples/bar/network` (NetworkManager over `kachel/dbus`), the bar's button `examples/bar/network.kl`,
  and the Wi-Fi tile and the network page in `control.kl`. Nothing was added to Kachel for it except the two functions of
  `kachel/dbus` below. Its guide is `docs/guides/network.md`; cases: `inspect/bar_network`, `_bare`, `_switch`, the run cases
  `run/bar_network_*` and `test/bar_network`. Since #323 the package is the built-in `kachel/network` (ADR 0121) and the run cases are `run/network_*`.
- What the example had to work around:
  - The saved connections give their values only by the method `GetSettings`, not as properties, so each one is read by a call.
  - `shell.on_change` tells only the changes after its registration: `start` reads the saved connections once, then follows them.
  - The `Id` of an active connection is not always the SSID ("Home 1" for "Home"): the joining network is found by the saved
    connection of its active connection.
  - An SSID is bytes (`ay`), not text: `kachel/dbus` gained `text_of` (the text when the bytes are UTF-8, else `None`) and
    `bytes_of` (the bytes of a text). That is the one change to Kachel for #301, decided by Claude, for review.
  - NetworkManager's device states carry the outcome: 120 is a failure with its reason, 110 to 30 (reason 60) to 40 to 100 is a switch
    between two networks and no failure; a VPN ended by the user (reason 2) is no failure either.
- Decided by Claude, for review: an unknown network is not connected (#303 does that); an enterprise network
  that is not saved is shown but not supported; a problem whose row is gone is shown at the end of the page; the page scans every 15 s while it is open; the
  Wi-Fi tile shows the network it is connected to, and a machine without Wi-Fi shows the cable in its place.
- Not done: no pulsing of the bars while joining (they are unlit), no VPN passwords, no hidden or non-UTF-8 names in the list.
