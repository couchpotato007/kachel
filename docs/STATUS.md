# Status

Last update: 2026-12-19

## Where we are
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
1. Review of the ADRs 0011–0017 by the user (`m1-language` is merged into `main`, 2026-12-19).
2. M2 "First bar" (spec issue #16, milestone `M2`) on the integration branch `m2-first-bar` (from `m1-language`).
   Done and closed: #17 rendering spike (ADR 0018), #18 units and colors (0019), #22 `std/json` (0020),
   #23 `std/re` (0021), #19 components and `kachel render` (0022), #20 children and elements (0023), #21 state,
   derived and bindings (0024, 0028), #24 event loop and `std/time` (0025), #25 `std/proc` (0026), #26
   `kachel/niri` with fake (0027), #27 niri socket backend (0029), #28 surfaces and `--headless` (0030).
   Open: #29 inspector, then #30 Wayland (automated test on headless sway, then the user's check on niri), #31 hot
   reload, #32 completion (sample bar, LANGUAGE.md compressed below 1000 lines; it is ~1260 now).
   All ADRs from 0018 on are proposed by Claude, for review.

## Open questions
See `docs/SPEC.md` section 14.
