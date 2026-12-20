# 0057: First round of JIT optimisation (M3-23, #73)

Date: 2026-12-20 · Status: accepted (proposed by Claude, accepted by the user 2026-12-20)

## Context
ADR 0035 point 11 sets the goals: fib, n-body and array loops within 2× of C `-O2`; the sample bar compiles in under
150 ms; a reload of one file in under 100 ms. #72 measured (release, 2-core container): fib 4.2×, n-body 158×,
arrays 97×. The CLIF (`kachel dump --stage=clif`) showed that every `xs[i] = v` called the generic update helper,
which built vectors and owned values per write. No profiler is in the devshell; `perf_event_paranoid` is 2, so
profiling one's own processes is possible.

## Decision
1. **Kept.** Single-index array writes and in-place record field stores are inline (bounds check, count check, store);
   the shared case calls the helper in a cold block (73-A, 73-B step 2). The benchmarks are rescaled so each C
   reference runs 80–90 ms (73-B step 1).
2. **Not kept**, because they measured slower: inline float instructions for `std/math` (n-body +12 %), and the depth
   as a hidden parameter in a register instead of the counter in `JitCtx` (fib +8 %; under the `tail` convention every
   register is caller-saved, so the parameter is spilled around each call). Their commits stay on a side branch; the
   goldens written for them (`run/float_inline`, `run/float_native_depth_ok`, `run/float_native_depth_overflow`) are
   kept, since they pin behaviour that holds today.
3. **Goals.** The compile and reload goals are met (release: bar compile 17 ms, reload 64 ms) and asserted in the
   default suite with a 10× margin (`bench::the_sample_bar_compiles_well_within_its_budget`, the reload test of #71).
   The 2× goal is not: after this round, release medians are arrays 4.2×, fib 3.8×, n-body 4.9×. Further work needs a
   profiler rather than reading CLIF; it moves to a follow-up ticket under #34 (M3-29), with `perf` in the devshell. The
   idle memory of the sample bar on the JIT (carried from #59 and #70) moves to a second follow-up (M3-30).

## Consequences
- ADR 0042's depth counter stays as it is.
- The numbers of each round go in the closing comment of its ticket and in `docs/STATUS.md`.

## 83-A: profiling (M3-29, #83)
Profiling only; no compiled code changed. The devshell has `perf` (`nix develop -c perf --version`, 7.3.9).
- `KACHEL_PERF_MAP=1`: after each JIT compilation, `kachel` appends one line per defined Kachel function to
  `/tmp/perf-<pid>.map`, in perf's JIT map format `<start hex> <size hex> kachel:<instance name>`. The size is the
  machine code size from Cranelift (`CodeInfo::total_size`). The line format is a unit test (`perf_map`).
- Profile a benchmark with `KACHEL_PERF_MAP=1 perf record -F 10000 -g -o DATA -- env -u PERF_BUILDID_DIR kachel run --backend=jit PATH`.
  `perf record` sets `PERF_BUILDID_DIR` for its child, and then Cranelift writes its own unprefixed lines into the same
  map file, so the child must be started with that variable unset.
- `perf annotate` cannot show JIT code: it needs the code bytes, which a perf map does not carry (`jitdump` would).
  Instruction-level hot spots are therefore given as offsets from the function start (`perf script -F ip,sym,symoff`).

## 83-B findings (Claude)
- `KACHEL_CODE_DUMP=DIR` (with `KACHEL_PERF_MAP=1`) writes the machine code of each compiled function to
  `DIR/<name>.bin`; `objdump -D -b binary -mi386:x86-64 FILE` then shows the instructions at the offsets of
  `perf script -F sym,symoff`.
- n-body: the hottest instructions are a `vdivsd` and stack reloads repeated at each of the six velocity writes:
  `mag = dt / (d2 * sqrt(d2))` is computed once in the source but six times in the code. Each inline write branches on
  "unique or shared", and Cranelift's elaboration places a pure value in each branch that uses it, so a value used by
  several writes is recomputed in each. Fix (83-C): a write first makes the array unique (a cold call that copies a
  shared array and gives back the unique one), and the store is in the block after the join, so the value is used in
  one straight line of blocks.
- fib: `gcc -O2` turns `fib(n - 1) + fib(n - 2)` into one recursive call and a loop (one `call fib` left in 306 lines
  of assembly), a different algorithm from the Kachel program, which makes both calls; the JIT does no such
  interprocedural rewrite (ADR 0035 does not ask for one). With the input read from a `volatile` (so it is not folded):
  C `-O2` 88 ms, C `-O1` (both calls kept) 205 ms, the JIT ~332 ms: 3.8× of `-O2`, 1.6× of `-O1`.
  **Decision (accepted by the user 2026-12-20):** the goal "within 2× of C" is measured for fib against the C reference compiled with `-O1`,
  the optimisation level at which the C code still makes both calls; the `-O2` ratio is reported next to it. For
  n-body and arrays the references stay at `-O2` (their C code keeps the algorithm). The C references read their
  sizes through a `volatile`, so no input is folded at compile time.

## 83-C (measured, not kept)
Writes restructured as "make unique in a cold call, then one store after the join" (branch
`worktree-agent-a6a926c3b2b1ea56a`, 49d31cc) measured about 8 % slower on arrays and n-body (release medians: arrays
342 → 374 ms, n-body 419 → 447 ms) and are not merged. The 83-B reading was partly wrong: of the two `vdivsd` left in
n-body's `main`, one is the energy loop's; the pair loop divides once. The hot spots now sit after that division and at
spills to the stack: live float values are spilled around the call of `std/math.sqrt` (every float register is
caller-saved), and each array access reloads the array's header through its slot. Kept from 83-C: guard tests for
writes after a copy, the C references read their sizes through `volatile`s, and `bench_compare` builds fib at `-O2` and
`-O1`. Numbers after this round (release medians, JIT / C): arrays 342 / 84 ms (4.1×), n-body 419 / 82 ms (5.1×), fib
355 / 89 ms (4.0× of `-O2`) and 355 / 201 ms (1.76× of `-O1`).
