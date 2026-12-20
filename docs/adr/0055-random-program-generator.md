# 0055: Random program generator (M3-18, #68)

Date: 2026-12-20 · Status: accepted (proposed by Claude, accepted by the user 2026-12-20)

## Context
SPEC 11.3 makes the interpreter the oracle of the JIT. Hand-written goldens cover the constructs one by one; #68 asks
for random well-typed programs from the M1 constructs, run with `--backend=both` (ADR 0040), with a fixed seed set in
the default suite, more seeds on demand, and every difference found reduced and kept as a golden.

## Decision
1. **Where.** The generator is test code of `kachel-cli`: `crates/kachel-cli/tests/random/` (module `gen.rs`, the
   reducer `reduce.rs`) used by `crates/kachel-cli/tests/random_programs.rs`. No new crate and no new dependency: the
   random numbers come from a SplitMix64 of its own, so a seed gives the same program on every machine.
2. **Programs.** Source text, generated type-directed: an expression is generated for a wanted type from an environment
   of typed variables, with a depth budget. Covered: `int`, `float`, `string` (literals, interpolation, `..`),
   `bool`, records (literals, fields, `with`), enums declared by the program (with and without payloads) and `match`
   with guards and a catch-all where needed for exhaustiveness, arrays (literals, index, `append`, `xs[i] = v`, `for`),
   maps (literals, lookup, insert, `for` over pairs), `Option` and `try`, closures (lambdas capturing locals, passed
   to and returned from functions), top-level functions, `while` with a bounded counter, and tail-recursive loops of
   a bounded count (self and mutual). Every computed value is printed, so a difference shows in the output. A program
   may panic (overflow, division by zero, index out of bounds): the panic is compared too. Programs terminate by
   construction (bounded loops and recursion only).
3. **Checks.** Each program is first checked (`kachel check --json`): a program the generator thinks well-typed that
   does not check is a generator bug and fails the test with the seed and the program. Then `kachel run
   --backend=both` with `KACHEL_LEAK_CHECK=1`; any E0018 (mismatch), exit 70 (leak) or internal error fails.
4. **Seeds.** The default suite runs a fixed set of 64 seeds. `KACHEL_RANDOM_SEEDS=N` (and optionally
   `KACHEL_RANDOM_FROM=S`) runs N seeds in an `#[ignore]`d test, meant for `--release`. A failure message names the seed,
   the program file it wrote under the test's scratch dir, and the reduced program.
5. **Reduction.** A greedy reducer over the generated program's statements and items (remove a statement, an item, an
   arm, replace an expression by a literal of its type), keeping a candidate when it still checks and still fails the
   same way (the same diagnostic code or the same exit). A reduced case is kept as a golden under
   `tests/golden/run/random_<seed>/` once the defect is fixed.
6. **Agent use (ADR 0010).** The generator also writes a program for a seed on request
   (`KACHEL_RANDOM_PRINT=SEED`, printed by the ignored test), so an agent can look at a seed's program.

## Consequences
- The suite gets slower by the 64 default programs (one process each); the on-demand run of 10 000 seeds is minutes
  in release.
- The generator is a second, independent writer of Kachel programs: when the language changes (#76, #77, #78), it
  changes with it.
