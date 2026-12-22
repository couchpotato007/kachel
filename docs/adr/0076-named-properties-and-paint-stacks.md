# 0076: Named properties and paint stacks instead of style utilities

Date: 2026-12-22 · Status: accepted (decided by the user in the M6 grilling session). Supersedes ADR 0033 and the surface
syntax of ADR 0062 and ADR 0070; amends ADR 0023 (`Button`). To be implemented in M6. The points under "Details" are proposed
(decided by Claude, for review).

## Context
ADR 0033 took Tailwind's vocabulary because agents know it. In use the lists of `s.*` utilities read badly: a workspace
button is one line of a dozen calls, the order of the list matters, and motion is spread over `transition_*`, `duration_*`,
`spring` and `tween`. Tailwind solves a problem of HTML, short class names on untyped tags, which a typed language with its
own elements does not have. An element also has exactly one background, border and shadow, so a look such as the taskbar of
Windows XP cannot be built. The user's goal: a shell that uses almost nothing at rest and sets no limits to its look.

## Decision
1. **Named properties.** Layout, text and behaviour are properties of the element, each written at most once, in any order:
   `padding = 6px`, `radius = 8px`, `min_width = ...`, `color = ...`. The `style` list and `kachel/style` are removed without a
   transition period.
2. **The look is a stack of paints.** `paint: [Paint]` lists what is painted in the element's box, from the bottom up: fills,
   gradients, borders and shadows, from M7 on images and custom shaders. There is no `background`, `border` or `shadow`
   property: one way to say it. `Paint` is a prelude enum, so a stack is an ordinary value that a function can return.
3. **Modifiers are blocks of data.** `hover`, `pressed`, `starting` and `exiting` take a block of properties that replace the
   base values while the modifier holds: `hover = { paint = [Fill(#316ac5)], color = #ffffff }`. The runtime switches them
   without running program code. There is no readable `hovered`; `on_hover` stays for program logic.
4. **No `Button`.** Every element takes `on_click` and the modifiers; a button is a component built on `Box`.
5. **Layout stays flexbox.** `Row`, `Column` and `Box` stay. A child of a `Box` can be placed with `place = TopRight` (the enum
   `Position`) and moved with `x` and `y`; elsewhere these three are a compile error.
6. **Lengths are lengths.** The 4px steps are gone. The palette stays as an optional package of `Color` constants.
7. **Reuse** goes through components (whole elements) and functions (paints, colors, lengths). There are no bundles of
   properties, and a parent's modifier reaches its children only through inherited text values.
8. **Text values** `color`, `size` and `weight` (from M7 `font`) are allowed on every element and inherited. Nothing else is.

```lua
fn face(top: Color, bottom: Color): [Paint]
  [Gradient(Down, [top, bottom]), Border(1px, #00000040)]
end

component TaskButton({text, active = false, on_click})
  Box {
    on_click = on_click,
    padding = 5px, radius = 3px,
    paint = if active then face(#1e52b7, #2a62d0) else face(#5a9bf5, #2f6be0) end ~ Ease(150ms),
    hover = { paint = face(#7db4ff, #4a86f0) },
    Text { text = text, color = #ffffff, size = 12px },
  }
end
```

## Details (proposed)
- **Properties.** Spacing: `padding`, `margin`, each also as `_x _y _top _right _bottom _left`, where the more specific one wins
  whatever the order; `gap`. Size: `width height min_width min_height max_width max_height`. Flex: `justify`, `align`, `align_self`
  (`Align`, which gains `Stretch` and `Between`), `grow` and `shrink` (`int`), `wrap` (`bool`). Look: `paint`, `radius`, `opacity`
  (`float`, 0.0 to 1.0), `translate_x`, `translate_y`, `scale` (`float`). The prop table in `kachel_sema::elements` stays the one
  source for the checker, the lowering and the UI.
- **Surfaces.** On `Popup`, `align` keeps meaning where it sits along the side that `placement` names, and on `Panel`, `margin` the
  distance to the edges. Both stack
  their children like a `Box`; a `Row` or `Column` inside arranges them.
- **Paints of M6.** `Fill(Color)`, `Gradient(Direction, [Color])` with evenly spaced stops, `Border(Length, Color)`,
  `BorderTop`, `BorderRight`, `BorderBottom` and `BorderLeft` with the same payload, and `Shadow({x, y, blur, spread, color})`.
  `Direction` has `Up Down ToLeft ToRight ToTopLeft ToTopRight ToBottomLeft ToBottomRight` (`Left` and `Right` are `Placement`).
- A `Text` takes the box properties too (padding, margin, sizes, `align_self`, `radius`, `paint`, `on_click`), not the container ones (M6-09).
- **A border is paint.** It takes no room in the layout; `padding` makes the room.
- **Options records.** A record literal written directly in a paint may leave fields out, as an element may leave out
  properties. A record that is not a literal has every field.
- **Modifier blocks** are checked against the prop table. Handlers, `id`, `text`, `place` and nested modifiers are not allowed
  in them. `pressed` wins over `hover`.
- A block is applied by laying its fields over the node's properties while it holds; the scene shows each block under `modifiers` with `active` (M6-05).
- A modifier that is not a block literal is E0333; an entry a block may not hold is E0334; an unknown entry is E0306 (M6-05).
- `justify = Stretch` acts as `Start` and `align = Between` as `Start`, as in CSS; on a `Popup` both place it at the `Center` (M6-02).
- `place` puts a child of a `Box` at one of the nine places of the Box's content box, out of the flow; `x` and `y` move it right
  and down; `x` or `y` alone mean `TopLeft`. In a `Row` or `Column` they are E0330 where the checker sees them, and ignored
  otherwise (M6-02).
- `size` is 0px or more and `weight` is clamped to 1 to 1000. The scene's `inherited` list names the values by
  their keys in `computed`: `color`, `text_size` and `font_weight` (M6-03, kept in M6-14).
- A computed `opacity` is clamped to 0.0 to 1.0 and a `scale` to 0 or more; a literal opacity outside that range is E0331.
  Transforms are paint only, as in M5 (M6-03).
- A `Gradient` with one color fills the box with it, with none paints nothing. `Direction` maps to the eight directions of ADR 0070
  (`Up` is `to_t`). Paints are drawn in stack order; a shadow is not painted under its box (M6-04).
- The defaults of `Shadow`'s options are `x = 0px, y = 0px, blur = 0px, spread = 0px, color = #00000040`; an unknown option is E0332 (M6-04).

## Alternatives
- Keep the utilities and add properties for the common cases: two ways to say everything.
- QML or Slint as they are: an own language for the UI beside the program, or JavaScript inside it.
- Pleamar's scenes: a declarative scene and Luau logic, with positions as coordinates. Coordinates break when texts change
  their length, and the type checker could not see across the two languages.
- Fixed properties `background`, `border`, `shadow`: shorter for one color, but custom shaders become a special case.

## Consequences
- Agents cannot carry over their Tailwind knowledge; the prop table, `kachel doc` and the diagnostics have to teach the names.
- A plain background is longer: `paint = [Fill(#333333)]`.
- All programs, goldens, guides and doc examples move once, in M6.
