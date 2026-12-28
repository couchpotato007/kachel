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

## Built (#268)
- **Built**: `icons.pixels` (`pixels.rs` in `kachel-image`, pure, with unit tests), `icons.broken(reason)` for a program's
  own reason, `Image(Bytes)` as `Paint.Pixels`, the picture of a notification (`Notification.picture`), and the guides
  `styles`, `icons` and `notifications`. The value is a `Bytes` with its own form: the magic `KPIX`, the version 1, the tag
  (picture or broken), a number (the hash of the tag and the body, the key), then the sizes and the premultiplied RGBA8
  pixels, or the reason. No new type: `Bytes` already exists, and the scene shows a `Bytes` as `bytes(N)` (the trap of
  `Reach.opaque`, which made every paint opaque, is gone).
- **Key**: `pixels:<16 hex>`, the number of the value, read by `stored_key` without decoding; two elements with the same
  pixels share one picture; `release` frees it with the last element that shows it. A key never reaches the file system.
- **Limits**: a side up to 4096 pixels; the data must hold `(height - 1) * stride + width * channels` bytes; the stride is
  at least `width * channels`. A notification keeps 8 bits a sample and 4 channels with alpha, else 3; another number of
  bits, or channels that do not match the alpha, is a broken picture with its own reason (`icons.broken`), for example
  "the picture has 16 bits per sample, only 8 are supported". A notification scales its picture to 128 pixels on the
  longest side. A reason is cut at `REASON_LIMIT` = 200 bytes, at a character. A broken picture is `Some` (not dropped)
  and shown as failed (W0017, once per key).
- **Order of the hints** (`kachel/notifications`, the specification 1.2): `image-data`, else `image_data`; `icon_data`
  only when neither those nor an icon name is sent. A hint of another type is as if it were not there.
- **Measured** (`scripts/notification-memory.sh`, 100 notifications with 256 x 256 RGBA pictures that all differ, through
  `--fake dbus`, `kachel run --headless --no-reload`; values in kB of VmRSS). Build profile: `cargo build -p kachel-cli
  --bin kachel` with the `dev` profile of `Cargo.toml` (the crate at opt-level 1, the dependencies at opt-level 2, debug
  line tables), in the devshell, on the 2-core container. The expected kept data is 100 x 128 x 128 x 4 = 6.55 MB.

  | run | backend | mode | before | all kept (history) | all shown | after `dismiss_all` |
  | --- | --- | --- | --- | --- | --- | --- |
  | 1 | interp | keep | 64,080 | 78,900 | | 77,464 |
  | 1 | interp | show | 62,612 | | 69,612 | 76,896 |
  | 1 | jit | keep | 61,156 | 66,880 | | 67,288 |
  | 1 | jit | show | 59,244 | | 64,848 | 67,192 |
  | 2 | interp | keep | 59,880 | 68,552 | | 75,840 |
  | 2 | interp | show | 65,668 | | 82,592 | 76,716 |
  | 2 | jit | keep | 68,600 | 55,984 | | 69,652 |
  | 2 | jit | show | 67,160 | | 78,616 | 71,812 |

  The timeline: a baseline at 0.8 s, the calls at 1.0 to 2.0 s, the value at 2.5 s, `dismiss_all` at 3.0 s, the value at
  4.0 s. The run takes about 17 s. The spread between two runs is about 10 MB, more than the 6.55 MB expected, so these
  numbers do not give a cost of one picture. That memory does not come down after `dismiss_all` is no leak: in five waves
  of 100 new pictures (128 x 128, each wave dismissed before the next one) the value stands still from the second wave on
  (interp keep 94,728 in waves 2 to 5; interp show 99,472 to 99,568; jit keep 83,780 to 83,820; jit show 88,528 to
  88,688). The freed pages stay with the process and are used again.
- **Found while testing, a defect of the language**: an element is live only where it is written as a child. The element
  that a plain function returns (`face(n)`), and an `if` or `match` that is the body of a component, are made once and do
  not follow their state, with no message. The guide `notifications` had both; it and the golden now write the `match`
  as a child. The defect has its own issue, to be fixed before the toasts (#269).
- **Not done**: the toasts that draw a picture in a shell are #269.
- **Tests**: unit tests of `pixels.rs` (the cut reason among them); `inspect/notifications_pictures` (the hint order with
  `image-data` and `image_data` in one call, padding, RGBA, a picture over 128, the four broken kinds with their reasons in
  `stderr`, a replacement, a shared key, a dismissal); `tests/notifications.rs`
  (`pixels_as_rex_rune_sends_them_are_answered_and_the_shell_lives`, `a_reload_keeps_a_shown_notification_with_a_picture`,
  the length of the picture before and after the reload); the golden `run/icons_pixels` and `inspect/pixels` unchanged. The
  "no longer held" of a dismissed picture is the loader's test `a_pixel_picture_that_is_no_longer_shown_is_freed`
  (`kachel-image`): the inspector shows no held pictures.

## Amendment (#272, proposed, decided by Claude, for review)
- Services send icons as PNG bytes too: the menus of `com.canonical.dbusmenu` give `icon-data` as a PNG file, and
  `Image(Bytes)` draws only what `icons.pixels` made. `icons.png(data, side)` makes such a picture (`pixels.rs`, `png`).
- The PNG's size in its header is checked before any pixel is read; a file over 4 MiB is broken, not read.
- The pixels are those of `decode_png`, premultiplied once; the scaling is the one of `pixels`.

## Measured for M14 (2026-12-27)
On the user's NixOS machine the first lookup delays the first frame of `examples/bar`: by about 0.2 s with the 11 data directories of the session and by
1 to 1.4 s with the 44 of the devshell (interpreter, against an empty `KACHEL_ICON_DIRS`; table in ADR 0110). A trace shows 30,970 `statx` calls on the
program thread before the first frame, because `read_theme` asks for each directory of the theme in each base, also where the base does not have the theme.
The list of noted paths is searched from its start each time as well. The measurement above used one base directory and could not show it.
**Decided by the user:** fixed in the first ticket of M14: a base without the theme costs one call, a base with it is listed instead of
probed, and a test limits the number of calls with many bases.

## Built (#280)
- **Listed, not probed**: a theme directory is listed once (`read_dir`, all entry names), a name is looked up in the
  listing, and `is_file` runs only for a listed name. `Probe::is_dir` is gone; a directory below the theme is found by
  walking its components through the listings of their parents.
- **Noted**: each base, the theme directory in it, the parent of each directory asked for below it, and each full path
  found. `Stamps` maps each path to its time; the check compares them as before.
- **A base without the theme** costs 4 calls at the first lookup (the base, the theme directory, `hicolor`, the listing of the base);
  a base that does not exist costs 1 call, and `Icons::find` leaves it out of the lookup. A second missing name in the same
  bases costs no call.
- **Links**: a symbolic link to a directory is followed; a dangling one is no directory.
- **Measured** (server, dev profile, `examples/bar` in the nested niri, `--backend=interp`, 44 data directories, five
  alternating runs): time to the first frame, median 3099 ms before, 539 ms after. One `strace -c` run each: `statx`
  28473 to 896, `openat` 1842 to 2064, `getdents64` 468 to 954.
- **Not measured**: the user's machine, a release build, a cold disk. The numbers are from this server and the dev profile.
