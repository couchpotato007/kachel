# 0058: Idle memory of a shell on the JIT (M3-30, #84)

Date: 2026-12-20 · Status: accepted (proposed by Claude, accepted by the user 2026-12-20). After a reload: amended by ADR 0097, point 6

## Context
ADR 0035 point 11: the idle memory of a shell on the JIT is not above the interpreter's. The sample bar idles at
19.7 MB VmRSS on the JIT and 15.3 MB on the interpreter (release, headless). A breakdown of `/proc/PID/smaps` (84-A):
+3.5 MB are clean, file-backed text pages of the `kachel` binary that only the JIT path touches (the compiler, which
runs once at start and at each reload); +0.66 MB is the malloc arena of the program thread (compile data, not given
back by trimming through the environment); the JIT code itself is 12 kB and the program stack 64 kB more.

## Decision
1. **Text pages.** After each compilation of a shell's program (at start and after a reload), `kachel` asks the kernel
   to drop the resident pages of its own executable text (`madvise(MADV_PAGEOUT)` on the `r-xp` mapping of the
   binary, found in `/proc/self/maps`). They are clean and file-backed: what the idle loop needs comes back on its
   next use, the compiler's pages stay out until the next reload. Linux only; a failure is ignored (it changes memory,
   not behaviour). It is not done for `kachel run` of a program without a shell, `test`, `bench` or `render`.
2. **Heap.** After the compilation the program thread (where the compilation's allocations were made) calls
   `malloc_trim(0)`; the compiler's data that a run does not need after compiling is dropped before the trim (the
   implementer reports what is kept alive and its size).
3. **Measure.** `/home/dev/.cache/kachel-m3-notes/mem/measure.sh` moves into the repo as `scripts/idle-memory.sh`
   (both backends, N runs, VmRSS after 5 s, JSON or a table), run on demand.

## Consequences
- The first event after a reload or the start may fault a few pages back in.
- If the JIT stays above the interpreter after this, the difference and its cause are recorded here and the goal is
  decided again with the user.

## 84-B (implemented)
Points 1 and 2 are in `kachel-ir` (`release_startup_memory`, `memory.rs`) and are registered by `kachel-cli` for the JIT
shell only: `Shell::after_main_starts` runs the hook once `main` has started, on the thread that compiled. The hook pages
out the executable's text (`MADV_PAGEOUT` on the `r-xp` mappings from `/proc/self/maps`) and calls `malloc_trim(0)`.
The JIT keeps nothing of the compiler that it could drop: `Product::clif` is already dropped, and what `Compiled` and
`JitCache` hold (the code unit with its Cranelift module, the tables, the entry shims, the closure map, the enum
definitions) is needed to run and to reload (ADR 0053). Cranelift's `JITModule` internals (declarations) cannot be
dropped from outside the crate.

Idle VmRSS, headless, after 5 s, 5 runs each (`scripts/idle-memory.sh`, kB):

| backend | before (run 1-5, mean) | after (run 1-5, mean) |
|---------|------------------------|-----------------------|
| interp  | 15280 15388 15380 15232 15264, mean 15308 | 15272 15264 15364 15236 15256, mean 15278 |
| jit     | 19524 19528 19640 19648 19660, mean 19600 | 14988 14868 14592 14804 14752, mean 14800 |

The JIT is now 478 kB below the interpreter instead of 4292 kB above it. The interpreter is unchanged (no hook). Point 2
was not measured alone: both points are one hook and the combined effect is reported. Raw logs: `84b-before.txt`,
`84b-after1.txt` in the notes directory.

## Amendment (2026-12-21)
2026-12-21: the release runs a second time after the first presented frame; the GPU's start faults the executable's text back in (measured on niri, Intel: 13 MB of text resident). `Shell::after_main_starts` takes the hook as `FnMut` and runs it once after `main` and once after the first frame the backend presents (per shell, that is per generation of a reload).

## Amendment 2 (2026-12-21, #104): clean read-only mappings
The user's data from #104: after the release, the `r-xp` mapping of the executable is 5.9 MB resident, and the remaining
~6.7 MB sit in its `r--p` mappings (the read-only data after the text, and the RELRO data). Point 1 pages out only the
`r-xp` mapping, so the `r--p` pages stayed resident.

The new rule: the hook pages out the mappings of the executable that are clean, read-only and file-backed. A mapping
qualifies when its perms are `r-xp` or `r--p` and its `Private_Dirty` in `/proc/self/smaps` is `0 kB`. A `r--p` mapping
with dirty pages is RELRO, relocated at startup: its pages are anonymous copies, and `MADV_PAGEOUT` would write them to
swap, so such a mapping is never paged out. A `rw-p` mapping is never paged out, even when clean. The selection is
`clean_executable_ranges` in `kachel-ir` (`memory.rs`), which reads `/proc/self/smaps` instead of `/proc/self/maps`.

Numbers (headless sway, lavapipe, `examples/bar` on the JIT, 6 s after start, 2 runs each; the full table is in
`wo104-numbers.md` in the notes directory):

| binary | VmRSS kB (mean) | RssFile kB (mean) | exe `r--p` first mapping kB | exe `r-xp` kB | exe `r--p` RELRO kB |
|--------|-----------------|-------------------|-----------------------------|---------------|---------------------|
| before (r-xp only) | 58430 | 35520 | 4072 | 528 | 1836 |
| after (clean r-xp and r--p) | 54904 | 31570 | 84 | 556 | 1840 |

About 3.5 MB less VmRSS and 4 MB less file-backed RSS in this measurement. The RELRO mapping (1836 kB, dirty) is not
paged out in either binary, as intended. The `r-xp` mapping is paged out in both binaries and is back at about 0.5 MB
after 6 s: the running bar faults text pages in again, the same as in point 1.

The user's check on niri (Intel Iris Xe, kernel 7.3.8, NixOS, 2026-12-21, at 4f3cc98), sample bar idle:

| binary | owner, mode | VmRSS | exe `r-xp` | exe first `r--p` |
|--------|-------------|-------|------------|------------------|
| `cargo build --release` in `~/.cache/kachel-target` | user, 755 | 23.8 MB | 2368 kB | 532 kB |
| `nix build .#kachel` in `/nix/store` | root, 555 | 40.4 MB | 14276 kB | 5376 kB |

The kernel ignores `MADV_PAGEOUT` on a file-backed mapping unless the process owns the file or could open it for
writing (`can_do_file_pageout` in `mm/madvise.c`; it closes a side channel on shared page cache). A binary in the Nix
store is owned by root and read-only, so its pages stay resident, and kachel cannot change that. They are clean and
file-backed: the kernel reclaims them first under memory pressure, so the higher VmRSS is cache, not memory kachel
holds. Decision (user): this is accepted and documented. The idle budget of ADR 0037 is met by a binary the user owns.
A copy of the binary to a user-owned place at startup was considered and rejected (disk, a copy per start, staleness).
