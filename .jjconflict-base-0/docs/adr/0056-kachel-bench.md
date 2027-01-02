# 0056: `kachel bench` and the C references (M3-22, #72)

Date: 2026-12-20 · Status: accepted (proposed by Claude, accepted by the user 2026-12-20)

## Context
SPEC 11.3 defines `kachel bench PATH [--runs n] [--backend b]` with the JSON
`{"benches": [{"name", "backend", "runs", "compile_ms", "run_ms": {"min", "median"}}]}`, and ADR 0035 point 11 sets the
goals: fib, n-body and array loops within 2× of C `-O2`; the sample bar compiles in under 150 ms. #72 is measurement
only.

## Decision
1. **Programs.** A benchmark program is an ordinary Kachel program with a `main`. PATH is a program (a `.kl` file, or a
   directory whose files form one program, as `kachel run` takes it) or a directory of programs: each direct
   subdirectory that is a program with a `main` is one benchmark, named by the subdirectory. The repo keeps
   `bench/fib/`, `bench/nbody/` and `bench/arrays/`, each with `main.kl` and the C reference `ref.c` computing the same
   result with the same algorithm and sizes; each prints one checksum line.
2. **What is measured.** `compile_ms`: from the source to code ready to run (analysis, lowering, monomorphization and
   the JIT compilation on `jit`; analysis and lowering on `interp`), once per program and backend. `run_ms`: each run of
   the initializers and `main` on fresh globals, `--runs` times (default 5); `min` and `median`. The program's output is
   kept from the first run only and compared with every later run's checksum line; a program that panics is reported
   with its panic and no times. `--backend` is `jit` (default), `interp`, or `both` (one entry per backend).
3. **Shell programs.** `--compile-only` measures `compile_ms` and does no run (`runs: 0`, `run_ms: null`); this is how
   the sample bar's compile time is measured (`kachel bench examples/bar --compile-only`). A program whose `main`
   starts a shell is not run without it: E0021 below covers neither case; running it is refused with the existing
   driver error of `kachel run` paths (no new code).
4. **No programs.** A PATH with no benchmark program (an empty directory, or one whose subdirectories have no `main`)
   is the driver diagnostic **E0021** "no benchmark program in PATH", with an `explain` text and a golden.
5. **C references.** The devshell's C compiler (`cc` from `mkShell`'s stdenv; added to the flake only if missing)
   builds each `ref.c` with `-O2`. The comparison is an `#[ignore]`d test, `crates/kachel-cli/tests/bench_compare.rs`,
   run on demand in release; it builds the references, runs `kachel bench bench --backend both --json --runs 5` and
   the C binaries 5 times each, checks that the checksums agree, and prints a table (ms and the ratio to C). It asserts
   nothing about times: timing in the 2-core container is noisy. #73 optimises against these numbers.

## Consequences
- New CLI command `bench` (SPEC 11.3), code E0021, `bench/` at the root, one ignored test.
- The numbers go in the closing comment of #72; `docs/STATUS.md` keeps the latest ones.
