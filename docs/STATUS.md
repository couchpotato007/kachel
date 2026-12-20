# Status

Last update: 2026-12-19

## Where we are
M2 "First bar" (spec issue #16, tickets #17–#32) is done and merged into `main` (PR #33, integration branch `m2-first-bar`;
M3 works on the integration branch `m3-speed`, based on `main`): units and colors, `std/json` with `serde`, `std/re`, components and
elements (Text, Row, Column, Box, Button) with an error placeholder, fine-grained signals (`state`, `derived`,
bindings), a calloop event loop with sources and fake time, `std/time`, `std/proc`, `kachel/niri` (fake and socket
backends), `kachel/shell` (`shell.bar`, `shell.each_output`), `kachel render`, `kachel run --headless --snapshot`, the
inspector socket and `kachel inspect`, a Wayland layer-shell backend, and hot reload. The sample bar is
`examples/bar/` (golden `tests/golden/inspect/sample_bar`). The user ran a bar on real niri: one bar per output,
clicks focus workspaces, 0.0 % CPU and 18 MB idle, monitor hotplug, sharp at scale 2. The Wayland backend is also
tested automatically against headless sway (`crates/kachel-cli/tests/wayland_sway.rs`; sway and grim are in the
devshell). A final review fixed 16 defects (released signal cells, cancelled timers, process groups and bounded line
sources, zero sizes, failed scopes, fractional scale, inspector timeouts and limits, ...). `docs/LANGUAGE.md` covers
M1 and M2 in 998 lines. Known gaps are listed in the closing comments of #16 and its tickets.
- ADRs 0018–0034 were proposed by Claude during M2 and accepted by the user, except 0033 (a draft for M4).
- ADRs 0035–0038 were decided by the user for M3 and later (see below).

M1 (issue #1, tickets #2–#15):
M1 (the language without UI, issue #1, tickets #2–#15) is done on the integration branch `m1-language`: lexer,
parser with recovery, HM inference with rows and constraints, packages, enums and exhaustive match, annotations and
`kachel annotate`, arrays/maps/`for`, `try`/pipes/panics, `kachel test`, the M1 standard library, `kachel query`,
and `docs/LANGUAGE.md` (952 lines, every block checked). A final review of the branch fixed ten defects
(parser recovery, pipes on parenthesised calls, E0317 ordering, E0206 for captured `let`, per-file `local` items,
unresolved variant patterns, E0005 for unreadable files, full-range `for`, `str.repeat` limits); deferred findings
are listed in the closing comment of #1. The test suite is `nix develop -c cargo test` (golden tests
at the CLI seam under `tests/golden/`, LANGUAGE.md blocks, annotate round trip, registry coverage). A sample program
lives in `tests/golden/run/sample_shell/`.
- `docs/SPEC.md`: normative for M1, M2 and M3, provisional for later milestones.
- `docs/adr/`: 0001–0010 accepted by the user; 0011–0017 proposed by Claude during M1, accepted by the user:
  0011 closures cannot assign to captures, 0012 package loading details, 0013 `(`/`[` at line start never continue
  a call, 0014 enum and match details, 0015 constraint details (float order), 0016 annotations and `annotate`,
  0017 standard library (`sum`/`sum_float`, `option.or_else`).
- `GLOSSARY.md`: domain terms (service, source, action, binding, package, ...).
- Tracker: GitHub Issues in `couchpotato007/kachel` (`docs/agents/issue-tracker.md`). Known gaps of M1 are listed in
  the closing comments of #2–#15.
- `.scratch/` (German): name ideas, discussion notes, research on Noctalia and Dux.

## Decided by the user
See ADRs 0001–0010. In short: name Kachel (`.kl`, binary `kachel`); Rust and a Nix flake; vertical slice with an
interpreter first, Cranelift JIT later, no AOT; RC with Perceus reuse; HM with structural records, a closed set of
constraints and optional annotations; Lua look with `|>`; packages are directories with `pub` / package / `local`;
services in Rust plus primitives for user services and CLI wrappers, no FFI, no async; signals and components, no
effect system; agent tools in every milestone.

## Details fixed by Claude while writing the spec
Reviewed and accepted by the user (2026-12-19). They are recorded in `docs/SPEC.md` and the ADRs. Arithmetic with
units and single-line strings are on the list of the validation shell (SPEC 14).

## M3 specified
M3 "Speed" was settled with the user in a grilling session (2026-12-19): spec issue #34, tickets #51–#74 (milestone
M3, native "blocked by" dependencies). Decisions: ADR 0035 (the JIT: whole language, monomorphization with an
instance cache, Perceus in stages, identical panics, guaranteed tail calls, stack limit, overflow checks always on, no
disk cache, hot reload with reference-counted code), ADR 0036 (one runtime value layout `kachel-rt` for both
backends), ADR 0037 (from M4: wgpu only, headless on lavapipe; supersedes ADR 0018), ADR 0038 (headless first), and an
amendment to ADR 0003 (the interpreter stays only as the oracle). SPEC sections 2, 7, 10.5, 11.3 and 13 were updated:
the old M4 is split into M4 "Styles and GPU" and M5 "Motion and panels"; later milestones moved by one.

## Next
1. ADRs 0011–0032 and 0034 were reviewed and accepted by the user (2026-12-19), with amendments to 0013 (`-` at line
   start), 0017 (`option.or_else` takes a function), 0028 (destructuring `for` items are signals) and 0034 (state kept
   by value across a reload). Their follow-up tickets are under #34. ADR 0033 stays a draft until the M4 spec.
2. M3 progress on `m3-speed` (strictly one ticket after another):
   - #51 tracer bullet: `kachel-jit` compiles the integer subset with Cranelift (ADR 0039); golden cases run on both
     backends, `tests/golden/jit_unsupported.txt` lists what the JIT does not pass yet.
   - #52 `--backend=both` and E0018 (ADR 0040); #53 `kachel dump --stage=clif`, E0019/E0020 (ADR 0041).
   - #54–#59 `kachel-rt` (ADR 0036, sections M3-04 to M3-09): one value layout for natives, services, signals, the UI
     tree, the inspector and the interpreter; the interpreter's `Value` is gone. The interpreter gets concrete types
     from a substitution per call frame. Idle RSS of the sample bar is 3 % above the pre-M3-04 value (carried to #73).
   - #60 tail calls in both backends (ADR 0042); #61–#66 the JIT covers the whole M1 language (ADRs 0043–0048):
     floats, strings, natives, plain RC, mono IR and `kachel dump --stage=mono`, closures, the instance cache,
     tuples/records, enums/match, arrays/maps/for. `jit_unsupported.txt` has 27 cases left, all M2 except
     `run/polymorphic_recursion_annotated` (pending user decision, see #74).
   - Next: #69 (components on the JIT) on the critical path to #74; also #67, #68, #72; #76 and #77 are independent.
   - Work orders and measurements outside the repo: `/home/dev/.cache/kachel-m3-notes/`.
3. Small follow-ups from M2: runnable LANGUAGE.md examples for `std/proc`, `time.after` and `kachel/niri`
   (main-axis alignment and spacers moved into M4).

## Open questions
See `docs/SPEC.md` section 14.
