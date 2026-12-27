# 0104: `kachel/media`, players over MPRIS

Date: 2026-12-26 · Status: accepted (decided by the user in the M13 grilling session). The points under "Details" are proposed (decided by
Claude, for review).

## Context
Players offer themselves on the session bus as `org.mpris.MediaPlayer2.*`. Several may run at once. Some, Spotify among them, name the cover
by a web address, and Kachel cannot load anything from the web.

## Decision
1. **All players are a list, and one is current:** the one that played last.
2. **Values and actions:** title, artist, album, position, cover; play and pause, next, previous, seek.
3. **Covers from the web are loaded by the service**, over `https` only, with a limit on the size and a cache. This stays inside
   `kachel/media`. A general `std/http` is a topic of its own.

## Details (proposed by Claude, for review)
- MPRIS does not report the position as it moves. The service computes it from the last known one, the rate and the time, and only while
  something reads it, so that a bar without a position display stays idle.
- An action that a player does not offer is marked as such, so that a program can leave its button out.
- Loading happens on the worker thread of the pictures (ADR 0079), with a time limit. A redirect must be `https` too. While it loads and
  when it fails there is no cover. The cache lies in the user's cache directory and has a limit.
- A headless run loads nothing from the web; the fake names a file for an address.
- What the `https` client adds to the binary is measured and recorded here.

## Alternatives
- Local covers only: no network in the runtime, but no cover for Spotify.

## Built (#273)
- **Decided** (Claude, for review): `kachel/media` in `crates/kachel-std/kachel/media/media.kl` (no Rust in the
  runtime): `Playback`, `Player`, `start`, `players`, `current`, `position`, `toggle`, `next`, `previous`, `seek`. A
  player is a bus name `org.mpris.MediaPlayer2.*` except `playerctld`; a name whose first read fails is not listed until
  its next signal; at most 32 are listed.
- **Decided**: the position is `Position` plus the time since its read times `Rate` while the player plays, on the grid
  of `time.now(500ms)`, kept within 0 and the length and never below the position read. An action (`seek`) counts the
  time with `time.current()`. A paused or stopped player reads no clock. A `Seeked` without an integer is ignored.
- **Decided**: the current player follows the order of point 1 by tick numbers. The bar's button shows it; the card
  shows the row that was chosen while it is open, and forgets the choice when it closes.
- **Decided**: the bar draws its symbols as shaders (play, pause, next, previous), not as text. A title is cut by `Text`
  itself (`computed.ellipsis`), at 200 px in the bar and at the card's width. A track without a title shows the name of
  its player; without a position there is no time line and no progress line.
- **Decided**: the progress line is dragged with `on_drag` (the press place `x` and `dx`): the line and the time show
  the place under the pointer, and the release calls `seek` once. A seek on a track without a usable id (none, `/`, or a text that is no path)
  is a `Seek` by the difference to the place.
- **Found** (the fake D-Bus): a method has one answer for all its arguments, so `GetNameOwner` cannot answer per name,
  and `GetAll` cannot change with a `set`. The package follows each player by its bus name and reads no owner; playback
  changes are tested on a private bus with zbus.
- **Gap for #275**: a plain click on the progress line seeks nowhere: `on_click` gives no place of the press, so a click
  without a drag does nothing. A press outside the card closes it, the middle click on the button included.
- **Tests**: golden `run/media_players` (metadata, marks, current, actions), `inspect/media_position` (the place moves
  while read, stands when paused, a read between two grid ticks), `inspect/media_idle`, `inspect/bar_media` (button,
  card, rows, fade, drag and SetPosition, Escape, the reset of the choice, the player leaving);
  `crates/kachel-cli/tests/media.rs` (twelve tests on a private bus); nested niri
  `the_sample_bar_shows_media_on_a_nested_niri`.

## Built (#274)
- **Decided** (Claude, for review): `crates/kachel-cover` is a crate of its own: `load(url, &Config) -> Result<PathBuf,
  CoverError>`, blocking, on `ureq` 3 with rustls, the bundled web roots and `ring` as the TLS provider, given in the
  TLS config (no process-wide install). No proxy, cookies or referrer; `User-Agent: kachel`. `Config` holds the cache,
  the limits and the roots, so the tests give their own roots.
- **Decided**: only `https`, no user or password. Redirects are followed by our code, at most 3, each target `https`.
  One deadline of 10 s for the whole load, redirects included; 4 MiB counted while reading; status 200.
- **Decided**: a PNG or a JPEG that `kachel-image` decodes. The size is read from the header first
  (`kachel_image::header_size`): a side over 4096 px is refused before any pixel is made (W0024).
- **Decided**: the cache is `$XDG_CACHE_HOME/kachel/covers` (mode 0700), a file per address named by a 128 bit FNV-1a of
  it; a load writes `NAME.PID.part` and renames it. At most 200 files and 64 MiB, the least recently used first, and our
  temporary files older than an hour. A file that is not of our name pattern is never deleted.
- **Decided**: `cover(id)` in `kachel/media` reads the native source `cover_raw`, keyed by its address, so a late answer
  only writes the cells of its own address. `kachel-ir/src/covers.rs`: one loader thread, newest of 16 first, a failed
  address asked again after 60 s; the thread ends with its owner, and a decoder panic is an answer.
- **Decided**: a hot reload carries the pictures, warnings and failure times to the next generation. A failed load is
  warning W0024, once per address and run; a headless run loads nothing from the web, also with `--real dbus`.
- **Decided**: the sample bar's card shows the cover in a 64 px box left of the texts (gap 10 px); without one the box
  keeps its size and shows a note drawn by a shader (`media_note_shape`), not a glyph.
- **Size** (release `kachel`, stripped): 38 324 600 bytes before #274; 42 844 800 with aws-lc-rs (measured in #274);
  40 723 624 with ring (+2 399 024, +6.3 % on the state before #274). ring is kept, as the smaller one.
- **Tests**: `crates/kachel-cover/tests/load.rs` (18, a local TLS server), the unit tests of `kachel-cover` and
  `kachel-ir` (`covers`, the reload), goldens `run/media_players`, `inspect/bar_media`, `explain/w0024`, and
  `tests/media.rs` (headless, on the real bus).

## Checked in #275 (proposed by Claude, for review)
- The covers have a thread of their own, not the picture worker of ADR 0079: a slow server would otherwise hold up every other picture.
- Two signal subscriptions per bus name stay for the run, because `on_signal` has no end. A browser takes a new name per process,
  so the subscriptions gather slowly.
