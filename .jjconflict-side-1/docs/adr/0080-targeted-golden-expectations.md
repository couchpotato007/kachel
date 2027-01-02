# 0080: Golden cases check named values, not whole snapshots

Date: 2026-12-22 · Status: accepted (decided by the user; amended 2026-12-22, see "Amendment: theme cases"). Amends ADR 0010.

## Context
The golden suite has 605 cases, 14 MB, 101 PNGs and about 23,000 lines of `out.json`. A render case stores the whole scene
tree: `render/props_flex` keeps 792 lines of JSON to check a dozen numbers. Two things follow:

- A change of the JSON format (a new field in `computed`) re-blesses dozens of cases at once, and nobody reads them. Blessing
  turns into accepting whatever came out; the numbers that matter are checked only in the implementer's report.
- ADR 0010 asks for "a golden test" per feature, so every feature adds a case whether or not it checks a behaviour of its own.

The cases of `check/` and `explain/` do not have this problem: their stdout is a few lines and is the thing checked.

## Decision
1. **An `expect` file.** A case may have a file `expect` with one expectation per line:
   ```
   # comment
   out.json #third bounds = {"x": 280, "y": 10, "w": 20, "h": 30}
   out.json #blue computed.inherited = ["text_size", "font_weight"]
   step:half #moved painted.x = 164
   stdout . presses = 1
   ```
   - The **target** is a JSON file the command writes (`out.json`), `stdout` (the whole stdout as one JSON document), or
     `step:NAME` (the stdout of the step that the `steps` file names, see the amendment).
   - The **selector** is `#ID`, the one node of the scene whose `id` is `ID` (anywhere in the document; none or several is a
     failure), or `.`, the document's root.
   - The **path** is a chain of keys and indices: `computed.padding[3]`, `children[0].bounds`.
   - The **value** is JSON. Numbers are equal within 0.01; everything else is equal exactly. An object must match whole
     (`bounds` lists all four fields).
   - A failure names the line, the expected value and the actual one, so writing an expectation is: write a guess, read the
     actual value, check it against what the program should do.
2. **What is no longer compared whole.** A JSON file named as a target is not listed in `artifacts` and is not kept in the
   case. When `stdout` or a `step:NAME` is a target, the case keeps no `stdout` file; the steps' `!` marks are still checked.
   PNGs and everything else in `artifacts` stay byte-exact. `kachel render` always writes the PNG beside the scene: when the
   scene `X.json` is a target and `X.png` is not an artifact, the harness deletes the PNG too.
3. **`expect` is written by hand.** `UPDATE_GOLDEN=1` never writes or changes it: what matters is the author's decision, not
   what the program printed.
4. **When to use which.**
   - A behaviour (layout, inheritance, hit testing, a state after a click): `expect`, with only the values that show it.
   - The format an agent reads (the scene JSON of `render`, `inspect tree`, `check --json`, `query`, `doc --json`): one full
     snapshot each, in a case named `*_format`.
   - A look: one PNG per kind of paint (fill, gradient, border, shadow, text, the transforms), not one per layout case.
   - A diagnostic: as before, one `check/` case per code, with its stdout.
5. **ADR 0010, point 1, amended:** "each code has a golden test" stays. A feature is inspectable when a golden case checks
   its behaviour with targeted expectations, not when its whole output is snapshotted.

## Consequences
- New M6 cases use `expect`; the M6 cases written before this ADR (`render/props_*`) move to it in the ticket that adds it.
- The cases of the old style utilities go away with `kachel/style` in M6-10. Thinning the other cases of `render/`,
  `inspect/` and `run/` (merging cases that check the same behaviour) is a later ticket, after M6-10.
- A format change touches only the `*_format` snapshots.
- A scene node needs an `id` to be checked. That is an ordinary prop, so test programs carry ids on the nodes they check.

## Alternatives
- Keep the snapshots and review blessed diffs harder: the diffs are too large to read, which is the problem.
- Rust unit tests for layout in `kachel-ui`: precise, but they bypass the CLI seam an agent uses (ADR 0010).
- A test DSL in Kachel (`kachel test` with scene asserts): more power than needed, and it would add language surface (ADR
  0001's minimalism) for the test harness only.
- `jq` expressions as selectors: another tool in the devshell and a second language in the cases.

## Amendment: theme cases (#150, accepted by the user)
Targeted expectations made a case smaller, but the suite still held one program per detail, so every change of the syntax
touched 90 to 170 files. Decided with the user on 2026-12-22:

1. **A case covers a theme.** One case holds one program about a theme (layout, inheritance, hover and press, panels, ...)
   and many expectations. Comments above groups of expectations say which behaviour they show. The name of the case says
   what the theme covers. A regression test of an earlier defect is marked with a comment that starts with `Regression:`.
2. **The rule for new tests.** New behaviour becomes an expectation in the fitting theme case. A new case is allowed only
   - for a new theme, or
   - when a process of its own is needed: a panic, a start error, other flags or variables, or an error that would hide
     another one (parser recovery in `check/`).
   There is no limit on the number of cases; it would only produce crammed ones.
3. **`check/`**: variants of one diagnostic share a program, with a comment at each error that names the variant. Every code
   keeps its exact output (ADR 0010).
4. **Named steps.** A line of a `steps` file may name its step: `NAME: COMMAND`, or `NAME: ! COMMAND` for one that must
   fail. A name is made of letters, digits, `_` and `-`, starts with a letter and is used once in the file. An expectation
   addresses it as `step:NAME`, so that a step added in the middle moves nothing. There is no addressing
   by number (`step:5`).
5. **Both execution backends.** Every case that runs a program runs on the JIT and on the interpreter, against the same
   expectations, stepped cases and cases with an `env` file included. Left out are only a case that names a backend itself
   (`--backend`) and a case with a file `interp_skip`, which holds the reason. A case never exists twice for the backends.
   The first pass of a shell run (a `run` with `--headless`, `--snapshot` or `--inspect-socket`, or an `mcp` with
   `--headless`) runs with `--backend=jit`, because a shell without a flag starts on the interpreter (ADR 0110). A case
   whose subject is the default run has a file `default_backend`, which holds the reason, and runs without a flag. A third
   pass, `golden_cases_with_a_change`, runs every stepped case with a second pass without a flag and with
   `KACHEL_CHANGE_AT=turn:2`, against the same expectations: it never blesses and never skips.
6. **`absent`.** The word `absent` as the value asks that there is nothing: `#box paint_run = absent` (no such field on the
   node, which must exist), `#ghost . = absent` (no node with this id).
7. **The guard.** The harness fails when a case outside `*_format` keeps a whole scene: in an artifact, in `stdout` or in the
   output of a step. The message names the case, the place and this rule. A scene is JSON with a node that has `bounds` and
   `children` (also inside a string, as in an MCP result), or the outline of `inspect tree`. Blessing is refused as well.
   Each format an agent reads has exactly one `*_format` case; `docs/test-overhaul/README.md` lists them.

`docs/test-overhaul/` maps every case of the old suite to the case and the expectation that covers it now.

A `stdout` file that exists is always compared whole, also in a case with step expectations; only an expectation on
`stdout` itself turns that off.
