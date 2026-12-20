# 0057: First round of JIT optimisation (M3-23, #73)

Date: 2026-12-20 · Status: proposed (decided by Claude, for review)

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
