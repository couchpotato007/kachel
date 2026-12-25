# Monitors

How the example shell `examples/bar` arranges the monitors of niri and keeps the arrangement (ADR 0094, ADR 0095). All of it is program
code: copy the packages `monitors` and `included` and the file `arrange.kl` into your own shell, and call `monitors.start()` and
`shell.window(Editor {})` in `main`.

## Arranging

A click on a monitor's name in the bar opens the editor, an ordinary window with the app id `kachel.monitors`. It stays open while
monitors are plugged in and out. Drag a box, or move the selected one with the arrow keys; the settings of the
selected monitor are below. A change applies at once and goes back after 15 seconds unless you choose Keep. Escape goes back at once, and a second Escape
closes the editor. Closing the window goes back too.

## Keeping the arrangement

niri forgets such a change when it ends. The shell therefore writes the confirmed arrangement to `~/.config/niri/kachel/outputs.kdl`, and
never touches `config.kdl`. Add one line **at the top** of `~/.config/niri/config.kdl`:

```kdl
include optional=true "kachel/outputs.kdl"
```

- niri 26.04 or newer is needed for `optional=true`, with which niri also starts when the file does not exist yet.
- The line belongs at the top because niri takes the first `output` block of a monitor. The block of the shell hides your **whole** block of that
  monitor, also settings that the editor does not know (`hot-corners`, `layout`, `focus-at-startup`). Delete the file to go back to yours.
- Until the line is there, the editor shows it. "Do not show again" hides the hint, for a line in another file that the shell does not see.

## Profiles

The shell remembers the confirmed arrangement of each set of connected monitors in `~/.local/state/kachel-bar/monitors.json` and brings it back
when the set is connected again, also when a monitor is at another connector. A set that it does not know turns all its monitors on, so a laptop
whose display is off at the dock is not dark without it. This works while the shell runs.

## Border colors

The colors of niri's border and focus ring follow the theme of the shell, in `~/.config/niri/kachel/colors.kdl`. Add its line **at the bottom** of
`config.kdl`, because niri takes the last color:

```kdl
include optional=true "kachel/colors.kdl"
```

The file sets colors only. Whether niri draws a border or a focus ring stays your choice. The picker window shows the line until it is there.

## With Nix

With Nix, `config.kdl` is a link into the store, but the directory `~/.config/niri` can still be written, and that is all the shell needs. Put the line
into the text of the configuration, such as `programs.niri.config` or the `source` of `xdg.configFile."niri/config.kdl"`. Do not manage the
directory `niri/kachel` itself with Nix, and do not link the whole directory `niri` into the store.
