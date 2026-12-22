# 0062: `Style` values, the fold and the scene fields

Date: 2026-12-20 · Status: proposed (decided by Claude, for review). Details of ADR 0033 for ticket #91 (M4-04).

The surface syntax is superseded by ADR 0076 (M6).

## Context
ADR 0033 fixes the vocabulary and the semantics of styles: `kachel/style` imported as `s`, a 4px scale, Tailwind v3's
palette, later wins, and inspectable utilities. It leaves open how a `Style` value is represented, how the UI reads it,
and what the scene JSON shows.

## Decision
1. **`Style` is an ordinary Kachel enum** in `crates/kachel-std/kachel/style/style.kl`, one variant per utility
   (`P(Size)`, `Px(Size)`, ..., `Gap(Size)`, `Bg(Color)`, `Fg(Color)`). `Size` is `Steps(int)` or `Pixels(Length)`.
   The utilities are one-line Kachel functions (`s.p(n)` is `P(Steps(n))`, `s.p_px(l)` is `P(Pixels(l))`). Utilities
   without an argument (M4-05, M4-06) are payload-free variants, exposed as `pub let` constants. No new runtime type is
   needed, and both execution backends handle styles like any enum.
2. **Variant order is part of the contract.** The UI reads a style by its tag, as it reads `Align`. The order of the
   variants is mirrored by a Rust table (`kachel-ui/src/style.rs`, `UTILITIES`: variant, written name, payload kind),
   and a unit test pins that table against the enum in `style.kl`. New utilities are appended at the end.
3. **One native, `step_raw`,** checks the step. A negative step panics at the call with `E0514` on both backends, the
   same way `time.now` raises `E0511`. Everything else is plain Kachel.
4. **The palette is generated** from Tailwind v3.4.17's `colors.js`: 22 families with shades 50 to 950, plus `black`,
   `white` and `transparent`, as `pub let` `Color` constants. The generator script is not part of the repo; the
   constants are.
5. **`style` is a prop of every element**, the last before `width` and `height`, default `[]`, declared once in
   `kachel_sema::elements`. Programs that do not import `kachel/style` still type-check: the package is loaded with
   the elements.
6. **The fold.** A node's computed style starts from its old props (until M4-07 removes them). Then the list is folded
   in order, and a later entry wins per field (`p` writes four sides, `px` two, `pt` one). An entry is `overridden`
   when every field it writes is written again by a later entry.
7. **Scene JSON.** Each node has `style`, the entries in a canonical written form (`p(2)`, `p_px(7px)`,
   `bg(#1e293bff)`), each with `overridden`. It also has `computed`: padding and margin as `[top, right, bottom,
   left]`, `background`, `gap` on `Row`/`Column`, and `color` on `Text`/`Button`. The written form is canonical, not
   the source text: a palette constant appears as its hex value, because the value does not remember its name.

## Consequences
- The package is always loaded, so the top-level lets of embedded packages (`std/*`, `kachel/*`) get an initializer
  only when the program reaches them (`kachel-ir/src/mono.rs`), and the style package is numbered last, so a program
  that uses no style compiles exactly as before (the dump goldens are unchanged). The interpreter still runs every
  initializer; the embedded lets are constants or lazy sources, so the output is the same. `kachel query symbols` lists
  `kachel/style` only when a project package imports it.
- `kachel doc kachel/style` is the full reference (ADR 0061). LANGUAGE.md has a short section on the concepts.
- Users could construct variants directly (`s.P(s.Steps(2))`). This is allowed but not documented; the functions are
  the documented way.
- M4-05 and M4-06 append variants. M4-08 adds the modifiers as variants that wrap a list.

## Amendment (2026-12-20, M4-08, decided by Claude, for review)
The modifiers are the variants `Hover([Style])` and `Pressed([Style])` (appended, as the consequences say), with the
functions `hover(styles: [Style])` and `pressed(styles: [Style])`: a list, not one `Style`. The fold flattens a list
while its modifier applies (the node's hovered or pressed state holds, and every modifier around it applies). The scene
shows a modifier as `{"utility": "hover", "active": bool, "styles": [...], "overridden": …}`; `active` is false when the
state does not hold or an enclosing modifier does not apply, and the entries inside are then not folded.
