# 0059: The JIT as the default backend, its refusals, and aarch64 (M3-24, #74)

Date: 2026-12-20 · Status: accepted (proposed by Claude, accepted by the user 2026-12-20)

## Context
SPEC 11.3 makes `jit` the default backend of `run`, `test`, `render` and headless runs, and the interpreter the oracle,
not a user feature. The JIT still refuses two constructs with E0017 (`kachel-jit` lower.rs, `RefusalKind`): a dynamic
function (polymorphic recursion, ADR 0050) used as a value, a component or a root, and a polymorphic local that a
lambda captures. With `jit` as the default, a program using one of them would stop with E0017 where it ran before.
ADR 0035 point 12 names aarch64 as a target; #74 asks for code generation of the whole golden suite for aarch64,
without running it.

## Decision
1. **Default.** Without `--backend`, `run`, `test`, `render`, `bench` and headless runs use the JIT.
   `tests/golden/jit_unsupported.txt` and the `JIT_SKIPPED` list of the LANGUAGE.md test are removed (both are empty).
2. **Refusals fall back.** When no `--backend` was given and the JIT refuses the program with E0017, the run goes on
   on the interpreter and prints the warning **W0011** "the JIT does not compile <construct> yet; this run uses the
   interpreter" at the construct (text and `--json`, with an `explain` text and a golden). With an explicit
   `--backend=jit` the refusal stays E0017. For a shell the choice is made per generation (a reload that removes the
   construct goes back to the JIT). LANGUAGE.md names the two constructs in a short "Limits" note, without
   documenting `--backend=interp`.
3. **aarch64.** The lowering becomes generic over `cranelift_module::Module` (the JIT keeps `JITModule`); a test
   lowers the mono program of every golden case that runs a program (the `run/`, `test/` and `render/` cases) for the
   aarch64 ISA through `cranelift_object::ObjectModule` (new dependency `cranelift-object`, same version as the other
   Cranelift crates, and the `arm64` ISA feature of `cranelift-codegen` if it is not on) and asserts that every case
   compiles without error. Nothing is linked or run. A construct that fails only on aarch64 is fixed or reported.
   Implementation (74-B): the check is `lower::cross_check`, switched on by `KACHEL_JIT_CROSS_CHECK`, which the golden
   harness sets for every case, so every case that reaches the JIT is also compiled for aarch64; a failure is an
   unexpected stderr line of that case. Since #256 a program that several cases share (`examples/bar`) is checked once
   per subcommand, not once per case: it is the same code each time, and it was a large part of the suite's time.
4. **LANGUAGE.md** gets what M3 changes for authors: tail calls (guaranteed, also through function values), the stack
   limit (E0506), `kachel dump` and `kachel bench`, under its line budget, every block checked on both backends.

## Consequences
- The JIT's E0017 is only seen with `--backend=jit`; W0011 tells an agent which construct keeps a program on the
  interpreter.
- The known gaps (the two refusals, the speed goal of #85) are listed in the closing comment of #34.

## Amendment (2026-12-20, decided by Claude, for review)
The line budget of `docs/LANGUAGE.md` is 1200 lines, checked by `crates/kachel-cli/tests/language_md.rs`; it was raised from about
1000 because the M2 examples and `kachel/style` need room.
Superseded the same day by ADR 0061: with the package reference in `kachel doc`, the budget is 1100 lines.

## Amendment (#277, decided by Claude, for review): the default shell
For a shell without a flag the default backend is the interpreter at the start, and the change to compiled code comes in place (ADR 0110).
A construct the JIT refuses in a shell is W0011 as before, and the shell stays on the interpreter. A program that is no shell keeps point 1.
