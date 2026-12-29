# 0093: `std/fs`: small files, watching and listing

Date: 2026-12-24 · Status: accepted (decided by the user in the M10 grilling session). The points under "Details" were
proposed by Claude and accepted by the user on 2026-12-24. Adds an exception to ADR 0008 (point 4).

## Context
A program can touch files only through a process. Remembering a choice, reading settings and listing the pictures of a directory are
ordinary needs of a shell. With an asynchronous read alone, a shell would show wrong colors in its first frame.

## Decision
1. **Read** a small text file directly, with a `Result`. This is the exception to "a slow operation is asynchronous".
2. **Watch** a file: a source that follows its content.
3. **Write** a text file: an action that never leaves half a file.
4. **List** a directory: a source.
5. **The usual directories** of the user (state, config, cache, home) can be asked for.
6. **Settings are not part of this.** A program combines `std/fs` and `std/json`. Settings as TOML stay in "Complete shell" (M15 since 2026-12-26).
   Dropped on 2026-12-29: settings are JSON written by the program (ADR 0089, "Amended for M15").

## Details (proposed by Claude, accepted by the user)
- A direct read has a size limit (1 MiB) and is refused while a binding or `derived` value is computed; there the watch is right.
- A write makes the missing directories, writes a file beside the target and renames it. It answers a callback with a `Result`.
- The list has the name, the kind and the time of change of each entry, sorted by name, and follows the directory.
- `--fake fs=DIR` lets a run see the files of `DIR` in place of the real ones. Writes stay in memory, are seen by later reads and are
  recorded in the fake log. The user directories are fixed paths there. A headless run without it uses the real files.

## Alternatives
- A `state` that remembers itself: less code for one case, but it hides where the data is and does not help with settings or lists.
- Processes only (`cat`, `find`): possible today, but asynchronous, without watching and without a fake.

## Built (#220)
- The write runs at once; its callback follows as a handler, so a read in the same handler already sees the new text.
- A write goes to a file beside the target, which is then renamed over it. There is no `fsync`: after a power failure the file
  system decides which of the two texts is there.
- A link is followed, so the link stays and its file is replaced, or made if it is not there yet; the permissions of the file
  stay. A read-only file is refused (#231).
- The size limit of 1 MiB holds for writes too.
- `DIR` of `--fake fs=DIR` stands for `/`; home is `/home/user` there, and `XDG_*` is not read.
- The line in the fake log is `{"WriteFile": {"path", "text"}}`.

## Built (#221)
- One inotify per run, made with the first source and closed with the last.
- A path is followed piece by piece, over links and missing directories, so a directory that appears is picked up.
- At most one read per 100 ms and source; a source of an open file or directory keeps `kachel run` alive, as a connected niri does.
- A change of the time of an entry inside a listed subdirectory is not followed (only the directory's own entries are).

## Built (#227)
- Pictures follow the fake file system too: under `--fake fs=DIR`, `~/` in a computed `Image` path and in `from_picture`
  is read below `DIR/home/user`.
