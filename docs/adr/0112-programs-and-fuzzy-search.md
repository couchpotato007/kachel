# 0112: `kachel/apps` and a fuzzy search for any list

Date: 2026-12-27 · Status: accepted (decided by the user in the M14 grilling session). The points under "Details" are proposed (decided by
Claude, for review).

## Context
A launcher needs the installed programs, a search and a look. Under ADR 0089 connections and logic that every shell does the same way are built
in, and what is a matter of taste is program code. The user asked where that line is for a launcher.

## Decision
1. **`kachel/apps` is built in:** the programs from the `.desktop` files, kept up to date while the shell runs, with name in the user's
   language, description, keywords, icon and actions ("New window"), and their start.
2. **A fast fuzzy search is built in and works on any list**, not only on programs.
3. **Everything else is program code:** which sources exist, how they are mixed and ranked, how often a program was used, the look. There is no
   "provider" in the runtime: a source is a function that returns entries.
4. **`examples/bar` shows it** with two sources, programs and open windows, those used often first. A calculator, files and emoji are not
   part of M14; a user writes them after the same pattern.

## Details (proposed by Claude, for review)
- The rules are those of the Desktop Entry Specification: `NoDisplay`, `Hidden`, `OnlyShowIn`, `NotShowIn`, `TryExec`, the order of the data
  directories (the first file of an id wins), and `Exec` with its quoting and field codes. No shell is used.
- A start goes through `niri.spawn` (ADR 0082), so the program outlives the shell. `Terminal=true` uses a terminal that the program names; without
  one the start is an error that says so.
- `DBusActivatable` programs are started by their `Exec`. Without `Exec` they are called over D-Bus.
- Reading happens on a worker; the list is empty until the first result. A changed directory is read again. Only listed directories are touched, and
  the number of file system calls has a test (the icon lookup showed why, ADR 0106).
- The search returns the matches with a score and the matched positions, so that a program can mark them. It ignores case and accents, and a
  match at the start of a word counts more. Equal scores keep the order of the list. It is `std/fuzzy`, native. Goal: 1,000 entries in under 2 ms.
- Headless there are no programs unless a variable or a fake names directories, as with the icons.

## Alternatives
- **A finished launcher service with providers:** less code for the user, but a framework that decides what a launcher is.
- **All of it in Kachel:** the parser would be possible, the search on each key press over all programs too slow on the interpreter.
