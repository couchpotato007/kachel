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

## Built (#284)
`std/fuzzy` is built: `search(list, query, texts)` is Kachel code over the native `rank` (`crates/kachel-rt/src/fuzzy.rs`, the
matching and the ranking without runtime types; `natives/fuzzy.rs` converts; `crates/kachel-std/std/fuzzy/fuzzy.kl`). Its guide is
`kachel doc guide fuzzy` (`docs/guides/fuzzy.md`); the reference line is in `docs/LANGUAGE.md`.

### Rules of the match (Decided, proposed by Claude, for review)
1. Folding of query and texts, the same for both: NFKD, marks dropped, lowercase, again without marks, then `ß` → `ss`, `æ` → `ae`,
   `œ` → `oe`, `ø` → `o`, `ł` → `l`, `đ` → `d`, `ı` → `i`. A character may give several folded characters, each with the scalar index
   of its original. Only the first folded character of an original can start a word, and a mark does not make the next letter start one.
   ASCII texts take a fast path.
2. The query is split at white space. Every word must match one of the texts of an entry; each word takes the text where it scores best
   (the first on a tie). The entry's score is the sum of its words.
3. A word matches when its characters occur in order. The best alignment counts (dynamic programming; a tie keeps the earliest positions):
   16 per character; the start of a word gives 8, doubled to 16 for the first character of the word; a character right after the previous
   one gives 8; a character takes the larger of the two; a gap costs 3 for its first skipped character and 1 for each further one, between
   matches only; 8 when the word is the whole text.
4. A text other than the first gives the word 3/4 of its score (integer division). A matching word scores at least 1.
5. Equal alignments keep the earliest positions; two words may mark the same characters, and their positions are merged.
Sorting: best score first, equal scores in the order of the list (stable). An empty query, or only white space, gives every entry score 0
and empty positions. No new diagnostic code.

### Tests
- Unit tests in `fuzzy.rs` (22): a mark inside a word; left-out letters; case; accents both ways; `strasse`/`Straße`; word start beats the middle (`fm` prefers
  `File Manager` to `Confirm`); camelCase; the best alignment and not the first one; a run beats scattered characters; several words in
  different texts; two words in one text; a word that matches nowhere; the 3/4 rule (64 and 48); the whole-text bonus (112); positions
  after an emoji and an accent; empty and white-space query; query longer than the text; empty texts, no texts, empty list; stable order;
  10,000 characters without overflow.
- Golden `tests/golden/run/std_fuzzy` (strings, records with several texts, accents, positions, the empty query, equal scores, no match;
  on both backends, with the leak check). The expectation in a UI case: `tests/golden/render/state` has `derived matches = fuzzy.search(...)`
  that follows the state `count` (`#found props.text = "found 1"`). `doc/list`, `doc/list_format`, `doc/guides`, `doc/guides_format` and the
  two `unknown_guide` cases list the new package and guide. `crates/kachel-cli/tests/leak_check.rs` has a fuzzy run on both backends.

### Measured (#284)
Release build (`cargo build --release -p kachel-cli`), 2 cores, 4 GB container. The program `measured-284/prog/template.kl` makes 1,000
entries (names of 10 to 25 characters, comments of 30 to 60, some with accents) and runs 50 searches in one process, timed in milliseconds
inside the program. 60 processes per query and backend; each sample is the time of one search (a batch of 50, divided by 50). `measure.sh`
and `summarize.py` give `measured-284/results.md`.

| query | backend | median per search | p95 per search | matches |
|---|---|---|---|---|
| `f` | JIT | 1.84 ms | 2.06 ms | 1000 |
| `fire` | JIT | 1.88 ms | 2.30 ms | 650 |
| `text ed` | JIT | 1.26 ms | 1.50 ms | 150 |
| `zzz` | JIT | 1.00 ms | 1.20 ms | 0 |
| `f` | interpreter | 6.85 ms | 8.44 ms | 1000 |
| `fire` | interpreter | 5.52 ms | 6.74 ms | 650 |
| `text ed` | interpreter | 2.80 ms | 3.50 ms | 150 |
| `zzz` | interpreter | 1.88 ms | 2.24 ms | 0 |

The goal (under 2 ms on the JIT) is met by the median of every query; the p95 of `f` (2.06 ms) and `fire` (2.30 ms) is over it.

An ASCII text is folded only when it has the characters of the word in order (`may_match`), and the buffers of the matches are used
again. Before that, `fire` took 2.24 ms (p95 2.84 ms); the other queries did not get faster beyond the noise of the measurement. In a Rust
timing before that change (`measured-284/native.txt`) the native `rank` was 1.17 ms of the 2.24 ms. The rest is the Kachel side: the texts
of each entry, the conversion of the arrays and the records of the result, estimated as the difference. Caching the folded texts of a list
between searches is not done.

## Built (#285)

Status of the points below: proposed (decided by Claude, for review).

- `kachel/apps` (`apps.kl` and the native `list_raw`, `plan_raw`, `report_raw`): `list()` is a source of the programs that are
  shown, sorted by lowercase name, then by id. `start` and `start_action` are actions (E0510 in a binding), kind 0 is an error,
  kind 1 an argv through `niri.spawn`, kind 2 a D-Bus activation. The D-Bus object path is computed in Rust from the id
  (`/` + id, `.` and `-` made `/` and `_`); the `Activate` and `ActivateAction` calls go to `org.freedesktop.Application`.
- `report_raw` is an extra intrinsic: it writes a D-Bus error as warning W0021, so a failed D-Bus start is visible in the log.
- The reading is pure Rust in `kachel-ir/src/apps`: `desktop.rs` (parse, visibility, the Exec tokenizer and field codes, the plan),
  `mod.rs` (directories through `Disk`, shadowing, depth 8, TryExec with a cache per reading) and `thread.rs` (the thread, its
  inotify watches via `follow.rs`, the debounce of 300 ms with a limit of 2 s).
- The watches are set before the reading. It reads again (at most 4 times) only when it found directories that were not watched
  before. On the way to a directory only the names that decide the way count, so other files there cause no reading. Watched
  directories are without links in them; what is below `/nix/store` is not watched, because only the links to it change.
- `apps.start` in a binding is a panic (E0510) also when the start would be refused, and not a quiet `Err`.
- A thread that cannot start or that panics leaves an empty list, so a headless run does not wait for ever.
- Measured: a headless run with 300 desktop files of 23 languages takes about 22 ms longer than one without files (debug
  build, five runs each). The reading is on its own thread, so the event loop does not wait for it.
- Rules: the first file of an id wins, even when it is hidden; a file without `[Desktop Entry]` is skipped and does not win; a
  localized empty value is ignored; a file over 1 MiB, a non-UTF-8 file, a FIFO and a file behind a link that is not a file are
  not read; an embedded `%i` or an unknown field code is an error of the start; a program with `Terminal=true` needs a terminal
  parameter, else the start is refused with a message that names it.
- Headless runs read only the directories of `KACHEL_APP_DIRS` (`:`-separated), and wait for the first reading, so their list is
  stable. Outside headless runs the directories follow the XDG rules through the shared `icons::data_dirs`.
- The list is carried across a hot reload (`ServiceFakes` carry, as for the covers); a shell's `list()` is empty until the first
  reading ends, and a start before that is refused.
- Tests: the parser and the reading as unit tests in `kachel-ir`; the thread with real inotify in temporary directories; the
  goldens `inspect/apps`, `inspect/apps_start` and `inspect/icons_headless_none`; `hot_reload`, `leak_check` and the nested niri
  test `apps_start_opens_a_window_that_outlives_the_shell_on_a_nested_niri`.
