# 0092: `kachel/material` and `std/color`

Date: 2026-12-24 · Status: accepted (decided by the user in the M10 grilling session). The points under "Details" are proposed
(decided by Claude, for review).

## Context
Colors that fit a wallpaper need a quantizer over all its pixels and the HCT color space of Material 3. That is no work for program
code. The standard library also has no function to change a `Color`.

## Decision
1. **`kachel/material`** computes a scheme from a picture (in the background) or from one color. Nothing more: it holds no theme.
2. **A scheme is an ordinary record** with the Material 3 roles for light and for dark. `{roles with primary = #cba6f7}` changes one.
3. **A theme does not have to use it.** A program may write the record by hand or use names of its own, such as those of Catppuccin.
4. **Styles:** `TonalSpot` (default), `Vibrant`, `Content`, `Monochrome`. The algorithm chooses the source color of a picture.
5. **`std/color`** has few functions: mix, set the opacity, lighter, darker, and read a color from a text.
6. **No theme is bundled.** Catppuccin is an example, written as an ordinary package.

## Details (proposed by Claude, for review)
- The picture has the two forms of ADR 0008: a source (`Async`) and an action with a callback. With the action a program changes the
  wallpaper and the colors in one handler.
- A missing or broken picture is an `Err`; the program decides what stays. The path rules are those of a computed `Image` path.
- Roles are named as in Material 3, in snake case (`on_primary`, `surface_container_high`).
- The library is chosen in the ticket by comparing its results with Google's reference implementation; candidates are the crates
  `material-colors` and `material-color-utils`. The same picture always gives the same colors.
- Lighter and darker work on the perceived lightness, not on the RGB values.

## Consequences
- Two shells may use the same roles, so components can be shared between them, but nothing forces them to.

## Built (#219)
- `std/color` has `mix`, `opacity`, `lighter`, `darker` and `parse`; `parse` reads `#rrggbb` and `#rrggbbaa` only.
- `mix` is premultiplied OKLab, as the gradients are; a transparent side gives no tint; the ends are exact.
- `lighter` and `darker` move the OKLab lightness, reduce the chroma off-screen; a negative amount changes nothing.
