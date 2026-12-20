# 0041: kachel dump, its output and its codes (M3-03)

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-20)

## Context
SPEC 11.3 asks for `kachel dump PATH --stage=STAGE [--function NAME] [--json]`, so that an agent can see what the JIT
made of its code. Only the stage `clif` exists now; `mono` (M3-12) and `low` (M3-17) come later. SPEC does not fix the
output format, the driver codes or how functions are named. This ADR records them.

## Decision
1. **Command.** `kachel dump [--json] --stage=STAGE [--function NAME] PATH`. `--stage` is required. The stage `clif` is
   the only one; `mono` and `low` are named in E0019 as not available yet.
2. **Content.** The Cranelift IR of each Kachel function the JIT compiles from `pub fn main()`: the initializers and the
   functions they reach. The IR is taken before Cranelift compiles the function, so it is the text the JIT lowered, not
   its optimized form. Shims are not included. The functions come in the order the JIT compiles them (`kachel_jit::dump_clif`).
   A program the JIT does not support gives E0017, as `run --backend=jit` does; a program without `main` gives E0002.
3. **Naming.** A function is named as in panic stack frames (its Kachel name). `--function NAME` keeps every compiled
   function with that name.
4. **Text output.** For each function a line `; function NAME`, then its IR. A blank line separates two functions.
5. **JSON output.** One line, with the keys in this order: `{"stage": "clif", "functions": [{"name": "...", "clif": "..."}]}`.
6. **Codes.** **E0019** "unknown stage": `--stage` is missing, names no stage, or names a stage that is not available yet;
   the message lists the stages that exist. **E0020** "no compiled function with that name": the message lists the
   compiled function names in compile order, each once. Both are driver errors: they go to stdout in the usual report
   form (text or `--json`), and the exit code is 1.
7. **Not a backend.** `dump` runs nothing and prints no program output. It is not part of the differential pass of the
   golden harness (which covers `run` and `test` only).

## Consequences
- The compile order and the IR text are part of the golden output, so a change to the lowering shows in
  `tests/golden/dump/`. Those goldens are snapshots of this implementation, checked by reading them.
- `docs/LANGUAGE.md` does not describe `kachel dump` yet: the file is at its 1 000-line target (SPEC, the list of docs).
- With `mono` and `low` the stage check stays in the CLI; the JIT API stays the same.
