# 0033: Styles as typed utilities (Tailwind ideas, not Tailwind syntax)

Date: 2026-12-19 · Status: proposed (draft by Claude after a discussion with the user; not scheduled; target M4)

## Context
M2 gives every built-in element its own style properties (`padding`, `spacing`, `background`, `radius`, `color`,
`size`, `align`, ADR 0023). That is enough for a first bar, but it scales badly: each new element and each new visual
feature adds properties to a table, values are free pixel numbers and colors, and there are no states such as hover.
M4 adds popups, panels and hover/focus states, so styling needs a model before then.

The layout engine is taffy (ADR 0018), which implements CSS flexbox and grid, so the layout model is already the
one of HTML and CSS. Tailwind CSS is the styling vocabulary that agents know best. Kachel is written mostly by
agents (ADR 0001, ADR 0010), so reusing that knowledge is worth a lot. The language stays minimal (Odin's approach):
built-ins instead of user abstractions.

## Decision (draft)
1. **A built-in `Style` type.** Elements take `style: [Style]`, a list of typed utility values. `Style` is a
   built-in enum-like type like `Align`; its constructors are the utilities. Later entries win over earlier ones.
2. **Tailwind vocabulary.** Utilities are named after Tailwind where a counterpart exists, so agents transfer what
   they know: `p(n)`, `px(n)`, `py(n)`, `gap(n)`, `w(n)`, `h(n)`, `bg(c)`, `fg(c)`, `rounded(r)`, `text_sm`,
   `text_lg`, `font_bold`, `justify_between`, `items_center`, `grow`. The exact list is fixed when it is built.
   (`px` collides with the `px(f)` conversion of ADR 0019; the naming of that pair is settled then.)
3. **Design tokens instead of free values.** A spacing scale (`p(2)` is 8px), named colors (`slate_800`) and radius
   steps (`Sm`, `Md`, `Lg`) are built in. Free values stay possible (`p_px(7px)`, `bg(#2e3440)`), but the tokens are
   the default, which keeps shells consistent and spares agents guessing pixel values. A theme is an ordinary
   package of constants.
4. **Variants as data.** `hover(...)`, `active(...)`, later `focus(...)` wrap utilities that apply in that state.
   States are signals, so a variant is reactive like any binding (ADR 0024).
5. **Composition, no cascade.** Styles are values: they are bundled in `let` constants and passed as props
   (`let card = [p(2), bg(slate_800), rounded(Md)]`, then `style = card ++ [gap(1)]`). There are no selectors, no
   global stylesheet and no class strings. An element sees only its own style; only text color and font are
   inherited by children.
6. **Inspectable.** The scene JSON lists each node's style utilities as written and the computed values, like a
   browser's inspector (ADR 0010).

Sketch:
```lua
Box { style = [p(2), bg(slate_800), rounded(Md), hover(bg(slate_700))],
  Text { text = "1", style = [text_sm, fg(slate_200)] },
}
```

## Consequences
- The per-element style properties of ADR 0023 are replaced by `style`; the migration happens with M4 and is
  mechanical. Semantic properties (`text`, `active`, `on_click`) stay properties.
- Typed utilities are checked by HM inference: a misspelled utility is a compile error, not a silently ignored
  class.
- Not decided yet: list concatenation syntax, whether `Style` values may be computed by functions (they are values,
  so presumably yes), grid utilities, transitions/animations (they belong with `spring`/`tween`).
