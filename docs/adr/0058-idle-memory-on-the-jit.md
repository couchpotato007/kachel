# 0058: Idle memory of a shell on the JIT (M3-30, #84)

Date: 2026-12-20 · Status: accepted (proposed by Claude, accepted by the user 2026-12-20)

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
