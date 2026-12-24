# 0089: Kachel ships capabilities, not finished shell features

Date: 2026-12-24 · Status: accepted (decided by the user in the M10 grilling session)

## Context
M10 was planned as "Theming": palettes from the wallpaper as a reactive source, and theme templates. The first draft had a theme
service, a bundled Catppuccin theme, a remembered choice and a built-in cross-fade. The user refused the bundled theme and the
cross-fade: Quickshell and AGS do not ship such things either, and what matters is that they can be written in the language.

## Decision
1. **What a program can write in Kachel is not built in.** Themes, pickers, remembered choices and transitions are program code.
2. **Where a program cannot write it, the missing capability is added in its general form**, not as the feature that needed it.
3. **Built in is what the language cannot reach or do well:** connections to the system (ADR 0008), decoding, GPU work, heavy computation.
4. **The examples are the proof.** A milestone's demo is written in Kachel alone; what it had to work around is a finding.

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
