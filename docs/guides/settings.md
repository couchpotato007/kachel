# Settings

The example shell `examples/bar` keeps its settings in a JSON file, `kachel-bar/settings.json` in the configuration directory
of the user: the clock (24 h or 12 h), the edge of the bar (top or bottom), the time of a toast, the two battery levels, the
stages of idleness and the lock before a suspend.
It follows the file while it runs, and it has a window to change the values (#306). It is program code: copy the package
`settings` into your own shell, change the path of its file (`file`), and read the values the way the bar does. The window
`preferences.kl` is a part of the bar: it uses its packages `theme` and `power`, so copy it with them or write your own.

## The file

The file is a JSON object. Each field is optional: a missing or null field has its default, and an unknown field is ignored.

- `clock`: `"24h"` (the default) or `"12h"`;
- `bar`: `"top"` (the default) or `"bottom"`;
- `toast_seconds`: from 1 to 60, 5 by default;
- `battery_low`: from 2 to 95 (in per cent), 20 by default;
- `battery_very_low`: from 1 to 94, 10 by default, and below `battery_low` (after the defaults too);
- the stages of idleness, each a switch and its minutes from 1 to 240, all switched off by default (`kachel doc guide idle`): on
  battery `battery_lock` (5 min), `battery_screens_off` (6) and `battery_suspend` (15), on mains `mains_lock` (10),
  `mains_screens_off` (15) and `mains_suspend` (30). The minutes of a stage are the field with `_minutes` at its end;
- `lock_before_suspend`: `true` locks the session before the computer sleeps, `false` by default.

A value out of range, a word that is not allowed, or a JSON error is a mistake. The message names the field, what is allowed
or the place of the JSON error (its line and column).

## What the window does

`kachel call settings toggle` opens and closes the window, and the button "Settings" of the control center opens it (the
panel closes). Each row changes the file at once:

- the clock and the bar change at once; an open panel of the bar moves to the new edge with the bar;
- a new toast time is for the toasts that come: a toast on the screen keeps the end it had;
- the battery levels change the warnings and the urgent battery symbol at once; a level can not pass the other one;
- "-" and "+" at their limit are quiet and do nothing, and so does a step that the levels do not allow.

The button "Wallpaper and theme" closes the window and opens the picker of the wallpaper and the theme. Escape closes the
window.

## The pattern for any program

The package follows the rules that the settings need, and a program with its own settings can keep them:

- The file is read when the program starts, and watched with `fs.watch` after that. A change by hand is read at once.
- The values in use are the last good ones. A broken file does not replace them: the program keeps the last good values, and
  it says why the file is not used, once, when the file goes from good to broken.
- A broken file is never overwritten by itself. Only the user's request writes the last good values (the button "Replace the
  file" asks first, with "Sure?").
- While the file is broken, the controls of the window are quiet and do nothing, and the window shows the reason.
- The program's own writes are not read back as an edit by hand: the watch is ignored while a write is under way.
- A failed write is one line in the window (a note), and the values in use stay as they were set.

Tell of the broken file after the notifications are there: the bar sends its notification through its own notification
service, so a call before it is lost. `settings.read()` reads the file, and `settings.follow(notify)` tells of a broken file
once the service runs (`main` of the sample bar does it in this order).

## What a write keeps

- Unknown fields are lost at the next write: the file is written from the settings of the program, so a field that the
  program does not know is not in the file any more.
- A value set back to its default leaves the file: the file holds only what the user changed, so 24 h, the top bar and the
  other defaults are not written.
- `fs.write` leaves the old file or the new one, never a part, and makes missing directories (see the guide of `theming`).

## Trying it

The golden cases `inspect/bar_settings` and `inspect/bar_settings_broken` run the bar on a fake file system (`--fake fs=disk`,
the file under `home/user/.config/kachel-bar/settings.json`), press the controls of the window and read the result with
`kachel inspect`. The pure rules (reading, the text of the file, the levels) are the tests of
`settings/settings.kl`.
