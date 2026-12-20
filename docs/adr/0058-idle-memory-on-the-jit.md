# 0058: Idle memory of a shell on the JIT (M3-30, #84)

Date: 2026-12-20 · Status: proposed (decided by Claude, for review)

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
