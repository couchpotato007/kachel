# 0106: `kachel/icons`, and pictures that are not files

Date: 2026-12-26 · Status: accepted (decided by the user in the M13 grilling session). The points under "Details" are proposed (decided by
Claude, for review). Extends ADR 0079 (`Image` takes a path).

## Context
Notifications and tray items name an icon (`firefox`) or send raw pixels. `Image` takes only the path of a file. The launcher of M14 needs
icon names as well.

## Decision
1. **`kachel/icons` finds the file of an icon name** by the freedesktop icon theme rules.
2. **The theme** is that of the user's GTK settings, else `hicolor`; a program can set another.
3. **An icon that is not found is `None`.** The program decides what to show.
4. **A picture may come from raw pixels** that a service received.

## Details (proposed by Claude, for review)
- The search takes the size and the scale it is shown at, follows the themes a theme inherits from, then `hicolor`, then the pixmaps
  directory. SVG and PNG; no XPM.
- A change of the theme in the settings reaches a running shell.
- Pixels are an opaque value that `Image` takes in place of a path. A size that does not match the data is a broken picture, as a broken
  file is. The scene names its size and a hash, so that an agent can compare it.
- A headless run searches only directories that it is given, as with system fonts (ADR 0079), so that goldens do not depend on the machine.
