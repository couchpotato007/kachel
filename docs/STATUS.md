# Status

Last update: 2026-12-19

## Where we are
M2 "First bar" (spec issue #16, tickets #17–#32) is done on the integration branch `m2-first-bar` (pushed; based on
`m1-language`, which is merged into `main`): units and colors, `std/json` with `serde`, `std/re`, components and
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
- ADRs 0018–0034 were proposed by Claude during M2, for review (0033 is a draft for M4: styles as typed utilities).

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
- `docs/SPEC.md`: normative for M1 and M2, provisional for later milestones.
- `docs/adr/`: 0001–0010 accepted by the user; 0011–0017 proposed by Claude during M1, for review:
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

## Details fixed by Claude while writing the spec (for review)
Status: proposed (decided by Claude, for review).
- `|>` has the lowest precedence; `x |> e` with a non-call `e` means `e(x)`.
- Strings cannot be indexed; `std/str` works on them. Strings do not span lines.
- `for` over a `Map` yields `(k, v)` in insertion order; there is no map literal.
- `int(f)` panics for NaN or out-of-range values; `/` on `int` truncates toward zero; `%` has the sign of the dividend.
- `ord` on `float` is `total_cmp` with every NaN equal and above +inf (ADR 0015); enum variants are ordered by declaration.
- An unresolved `num` variable in `main` or a test defaults to `int`.
- Diagnostic code ranges: `E00xx` driver, `E01xx` syntax, `E02xx` names and packages, `E03xx` types, `E04xx`
  patterns, `E05xx` runtime panics (`E0501` overflow … `E0510` write in a binding), `W0xxx` warnings.
- `kachel run` panics: JSON on stderr with `--json`, exit code 101. `kachel annotate` applies inferred signatures.
- No project manifest: the project root is the directory given to `kachel`; a single file is its own package.
- `Length` and `Duration` are `num` (so `2px * 3px` is allowed); scaling via `px(f)` and `float(l)`.
- Hot reload keeps a component's state if position, name, and the state's name and type are unchanged.
- Inspector socket at `$XDG_RUNTIME_DIR/kachel/<pid>.sock`, JSON-RPC 2.0.

## Next
1. Review by the user: ADRs 0011–0017 (M1) and 0018–0034 (M2); then merge `m2-first-bar` into `main`.
2. M3 (Cranelift JIT, `docs/SPEC.md` section 13): write its spec issue and tickets.
3. Small follow-ups from M2 that fit anywhere: main-axis alignment/spacer for Row and Column (a right-aligned clock;
   see ADR 0033), runnable LANGUAGE.md examples for `std/proc`, `time.after` and `kachel/niri`.

## Open questions
See `docs/SPEC.md` section 14.
