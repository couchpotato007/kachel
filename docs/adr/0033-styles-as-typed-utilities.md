# 0033: Styles as typed utilities (Tailwind's vocabulary, not Tailwind's syntax)

Date: 2026-12-19, decided 2026-12-20 · Status: accepted (drafted by Claude, decided by the user in the M4 grilling
session, 2026-12-20). Implemented in M4.

## Context
M2 gives every built-in element its own style properties (`padding`, `spacing`, `background`, `radius`, `color`,
`size`, `align`, ADR 0023). That is enough for a first bar, but it scales badly: each new element and each new visual
feature adds properties to a table, values are free pixel numbers and colors, and there are no states such as hover.
M5 adds popups, panels and motion, so styling needs a model before then.

The layout engine is taffy (ADR 0018), which implements CSS flexbox, so the layout model is already the one of HTML and
CSS. Tailwind CSS is the styling vocabulary that agents know best. Kachel is written mostly by agents (ADR 0001,
ADR 0010), so reusing that vocabulary is worth a lot. The language stays minimal (Odin's approach): built-ins instead
of user abstractions.

## Decision
1. **A built-in package `kachel/style`.** Utilities, modifiers and tokens are items of this package, not prelude
   names, so they never collide with a program's locals. The documentation and the examples import it as `s`
   (`import "kachel/style" as s`). It exports the type `Style`.
2. **`style: [Style]` on every element.** An element takes a list of utilities. Later entries win over earlier ones;
   an overridden entry is no error and no warning. The per-element style properties of ADR 0023 (`padding`,
   `spacing`, `background`, `radius`, `color`, `size`, `align`, and the Button's `color`, `background`,
   `active_background`) are removed, without a transition period. Semantic properties (`text`, `active`, `on_click`)
   stay. A style that depends on state is an ordinary reactive expression (`style = if ws.active then on else off`).
3. **Tailwind v4 vocabulary.** Utilities are named after their Tailwind v4 counterpart, with `_` for `-`: `s.p(2)`,
   `s.px(4)`, `s.gap(1)`, `s.bg(c)`, `s.fg(c)`, `s.rounded_md`, `s.text_sm`, `s.font_bold`, `s.justify_between`,
   `s.items_center`, `s.grow`. Because of the namespace, `s.px` does not collide with the conversion `px(f)` of
   ADR 0019, which stays as it is.
4. **Tokens.**
   - Spacing and sizes take an `int` step of the 4px scale: `s.p(n)` is `n × 4px` for any `n ≥ 0`. A negative step
     panics at the call with a new runtime code (E05xx, with an `explain` text). Free lengths have a `_px` suffix:
     `s.p_px(7px)`, `s.rounded_px(5px)`.
   - Colors are `Color` constants with the names and the **hex values of Tailwind v3's palette** (`s.slate_800`); v4's
     OKLCH values are not used, since their sRGB conversion depends on rounding. They are ordinary `Color` values, usable
     wherever a `Color` is expected. Any color is accepted: `s.bg(#2e3440)`.
   - Radius and text steps are fixed utilities in v4's naming (`s.rounded_xs` ... `s.rounded_full`, `s.text_xs` ...
     `s.text_3xl`, `s.font_normal` ... `s.font_bold`), with v4's values; no prelude enum.
   - A theme is an ordinary package of constants.
5. **Modifiers.** `s.hover(...)` and `s.pressed(...)` wrap utilities that apply while the pointer is over the element
   or presses it. Tailwind's `active:` is called `pressed`, because `active` is the Button's semantic property; the
   wrappers are called *modifiers*, because *variant* means an enum variant (GLOSSARY). Program code cannot read hover
   or pressed state in M4 (no `hovered` signal, no `on_hover`); that comes with popups in M5.
6. **Flex containers stay elements.** `Row` and `Column` are the flex containers, their direction is the element;
   `Box` stacks its children. There are no `s.flex`, `s.flex_row`, `s.flex_col` utilities, so there is one way to say
   it. `s.gap(n)` replaces `spacing`, `s.justify_*` is the main-axis alignment (new), `s.items_*` the cross axis
   (replaces `align`), `s.grow` and `s.shrink` act on children. There is no `Spacer` element: a `Box` with `s.grow` is
   one.
7. **Utility set of M4.** Spacing (`p*`, `m*`, `gap`), size (`w`, `h`, `min_*`, `max_*`), flex (`grow`, `shrink`,
   `justify_*`, `items_*`), colors (`bg`, `fg`, `border_color`), borders (`border`, `border_*`), radius (`rounded_*`),
   text (`text_*`, `font_*`), `opacity`, and the modifiers `hover` and `pressed`. The exact list is fixed in the
   implementation ticket and documented in LANGUAGE.md.
8. **Composition, no cascade.** Styles are values: they are bundled in `let` constants, computed by functions and
   combined with `array.concat` (`style = array.concat(card, [s.gap(1)])`); no new operator. There are no selectors,
   no global stylesheet and no class strings. An element sees only its own style; only text color (`fg`), text size
   (`text_*`) and font weight (`font_*`) are inherited by children.
9. **Inspectable.** The scene JSON lists each node's utilities as written, marks overridden ones (`overridden`), and
   gives the computed values, each marked `inherited` where it comes from a parent; containers show direction, `gap`,
   `justify` and `items`. Nodes carry `hovered` and `pressed`. The inspector gains `pointer` (SPEC 11.4).

Sketch:
```lua
import "kachel/style" as s

let card = [s.p(2), s.bg(s.slate_800), s.rounded_md]

Box { style = array.concat(card, [s.hover(s.bg(s.slate_700))]),
  Text { text = "1", style = [s.text_sm, s.fg(s.slate_200)] },
}
```

## Alternatives
- Prelude names (`p(2)` without a namespace): shorter, but `p`, `w`, `h` collide with locals; rejected by the user.
- Descriptive names (`s.padding(2)`, `s.background(...)`): readable, but agents would have to learn them; rejected.
- `Box` with `s.flex_col` instead of `Column`: two ways to say the same thing.
- A `++` operator for styles: a new operator for one use; `array.concat` exists.

## Consequences
- Typed utilities are checked by HM inference: a misspelled utility is a compile error, not a silently ignored class.
- All examples, LANGUAGE.md blocks and goldens move to `style` once in M4 (mechanical).
- Later (M5): shadows, gradients, grid, `flex_wrap`, `self_*`, transitions, a program-visible hover signal.
