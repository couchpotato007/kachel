# 0095: A shell keeps niri settings in files of its own, which niri includes

Date: 2026-12-24 · Status: accepted (decided by the user in the M11 grilling session). The points under "Details" are proposed
(decided by Claude, for review). Replaces the plan of SPEC 12 to rewrite the `output` blocks of `config.kdl`.

## Context
A change through niri's IPC does not survive a restart. Rewriting `config.kdl` risks the user's comments and is impossible when Nix
manages the file. niri includes other files (25.11), also optional ones (26.04), and reloads when one changes. DankMaterialShell keeps
its settings in a directory `dms/` in the same way.

What niri 26.04 does with a setting that is given twice: of two `output` blocks for a monitor the **first** counts, as a whole; of two
colors the **last** counts.

## Decision
1. **The example shell writes files of its own** beside `config.kdl`: `kachel/outputs.kdl` and `kachel/colors.kdl`.
2. **The user adds two `include` lines once.** The shell never writes `config.kdl`. When it does not find the line, the editor shows it
   to copy.
3. **`outputs.kdl` is included at the top, `colors.kdl` at the bottom**, because of the two rules above. The user's old blocks can stay.
4. **All of it is Kachel code** with `std/fs`. Kachel has no KDL writer.
5. **A monitor profile is kept for each set of connected monitors**, without a name: the last arrangement the user confirmed. It comes
   back when the same set is connected again.
6. **A set without a profile turns all its monitors on** and leaves the placement to niri. Otherwise a laptop whose display is off at the
   dock would stay dark when it is taken away.

## Details (proposed by Claude, for review)
- Monitors are named by make, model and serial number, as niri does. Without a serial number, or when two are equal, the connector
  name is used.
- The profiles are one JSON file in the state directory of the shell. `outputs.kdl` holds only the arrangement in use.
- A profile is applied through the IPC and written to `outputs.kdl`, so it also works before the `include` line is there.
- Only a change of the set of connected monitors applies a profile, never a change of their settings.
- The line is looked for in `config.kdl` only. A line in another included file is not found, so the hint can be dismissed.

### Settled in #241
- The files are the package `examples/bar/included`: the text, the `include` line, the hint and a KDL string. The blocks are
  `examples/bar/monitors/kdl.kl`.
- The file is written once niri reports the confirmed arrangement, about a second after the last change. An equal text is not written, because
  niri loads its configuration again at each write.
- The line is found when it begins with `include` and names `"kachel/outputs.kdl"`; `config.kdl` is watched, so the hint goes when the line
  is there. `Copy` uses `wl-copy`. `$NIRI_CONFIG` is not looked at.
- A monitor that is off is written as `off` alone, and a mode that the monitor does not report is left out.

### Settled in #242
- The profiles are `~/.local/state/kachel-bar/monitors.json`, one list of monitors per set (`examples/bar/monitors/profiles.kl`). A monitor is
  recognised by make, model and serial number; of equal ones each gets the settings of its connector, and one at a new connector what is left.
- A change of the set is noticed with `shell.on_change` (ADR 0098). It drops an unconfirmed change first.
- **The first set of a run without a profile keeps what the user configured**, unless all its monitors are off. Otherwise the shell would turn on a
  monitor that the user turned off in `config.kdl`, at its very first start. A set that comes later turns all its monitors on.
- For a set without a profile `outputs.kdl` is written with what niri then has, because the old text is of another set and could turn off a
  monitor at the next start. A shell with no profile at all writes nothing.
- Nothing is sent when the monitors already have the settings of the profile, as at the start of niri with the included file.

### Settled in #243
- `active-color` is the accent of the theme and `inactive-color` its button color, for `border` and `focus-ring` (`examples/bar/borders.kl`).
- The file is written when the colors change (`shell.on_change`), and at the start and when the line appears in `config.kdl`, so that it exists where
  it is included. A shell that does not know of a line writes it at a change of the theme only.
- The hint is in the picker, where the theme is chosen.

## Consequences
- niri 26.04 or newer is needed for `include optional=true`.
- A block in `kachel/outputs.kdl` hides the user's whole block for that monitor, also settings the editor does not know
  (`hot-corners`, `layout`, `focus-at-startup`). The guide says so.
- **Remaining risk:** when the shell does not run while the dock is taken away, the display that was off stays off. The editor warns before
  the built-in display is turned off.
