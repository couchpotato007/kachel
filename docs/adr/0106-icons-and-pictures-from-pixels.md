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

## Built (#266)
- **Built**: `kachel/icons` with `find`, `find_in`, `theme` and `set_theme` (the guide `icons`). The lookup is native
  and pure (`kachel-ir/src/icons.rs`, unit tests on temporary directories); the theme is read from the GTK settings with
  `fs.watch`, so a change of `gtk-4.0/settings.ini` reaches a running shell. `KACHEL_ICON_DIRS` works as
  `KACHEL_FONT_DIRS` does: a headless run searches its directories only, and reads the settings only when it is set.
- **Lookup order** (decided while building): theme by theme, the exact size first, then the nearest; a directory of the
  matching scale (`24x24@2x`) comes before one with the same number of pixels; a raster picture smaller than needed
  comes after every other candidate; the inherited themes, then `hicolor`, then the files directly in the base
  directories, then `pixmaps`.
- **Binding updates**: a binding that calls `find` is evaluated again when the theme or its own inputs change. An icon
  installed later is seen by the next evaluation that is at least 5 s after the last check of the directories. No timer
  and no watch of directories; a binding that is not evaluated again keeps its answer.
- **Measured** (test profile: dependencies optimized, the crate at opt-level 1; 2-core container; a theme of 120
  directories and 3,000 PNG files, half of the names missing; one cold `Icons` per number; the files in the page cache;
  three runs): one name found first 2.4 to 2.5 ms; one name missing first (every directory is read) 5.7 to 6.4 ms; 50
  names first 6.1 to 6.7 ms; 200 names first 8.4 to 9.0 ms; the same 200 again 0.08 to 0.09 ms. The first use of a theme
  costs about 6 ms once (the index and one `read_dir` per directory); after that a new name costs about 15 us. Before
  the directories were listed (one probe per file and directory): 43.5 ms for 50 names, 143.9 ms for 200.
- **Decision on the measurement** (Claude): accepted. The design's limit of 5 ms for 50 new names is missed by about 1
  to 2 ms, once per theme and after a change of its directories. That is below a frame at 60 Hz (16.7 ms), not at 240 Hz
  (4.2 ms). No release build was measured, and a cold disk was not measured.
- **Not done**: XPM files; symbolic icons are not recolored; a name is not shortened at its dashes; no gsettings; no
  timer for a theme that changes while nothing is evaluated.
- **Tests**: the golden `inspect/icons` (the theme, every rule above, `set_theme`, a settings change in a running shell,
  the `find_in` directory, names with `..`), `inspect/icons_set_theme_binding` (E0510 for `set_theme` in a prop),
  `inspect/icons_headless_none` (no variable: no directory, no settings), and the unit tests of `icons.rs`. An absolute
  path that is an image file is tested by the unit test only: a golden cannot name the absolute path of its own directory.
