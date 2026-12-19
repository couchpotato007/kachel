# 0022: Components, elements and kachel render

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-19)

## Context
M2 ticket #19 is the first vertical slice of the UI: components, the built-in elements `Text` and `Row`, and the
`kachel render` command that lays out one component and writes a PNG and a scene JSON. The work order fixes the
grammar and the semantics. This ADR records the details it left open.

## Decision
1. **Description and instance tree.** Evaluating an element expression yields a description (a built-in kind with its
   props and children, or a component with its props record). It does not run component bodies. `kachel-ui` `build`
   turns a description into an instance tree, running a component body once per instance. Expansion is lazy, so
   recursive components work.
2. **Closed props record.** A component's props type is the closed record of its props pattern, inferred from the body
   like function parameters. A `: type` annotation after the pattern fixes it. An element sets a prop by name; an
   unknown prop is `E0306`, a missing prop without a default is `E0305`, and a prop set twice is `E0306`.
3. **No children on components.** Only `Row` takes children. A child on a component or on `Text` is `E0307`.
4. **Bare names.** A bare name in an element is a prop `name = name` when the element has a prop of that name, and a
   child (an expression of type `Element`) otherwise. `Text { text, color }` sets two props; `Row { padding, e }` with
   a local `e` takes `e` as a child. The parser keeps bare names apart (`ElementEntry::Bare`), so the checker and the
   lowering decide the same way from the prop table.
5. **Built-in defaults.** `Text`: `color` `#ffffffff`, `size` `14px`. `Row`: `spacing` `0px`, `padding` `0px`. Props of
   an element are passed to the runtime in label order.
6. **Layout.** taffy 0.17: a `Row` is a flex row with gap `spacing`, uniform padding and children centred vertically.
   A `Text` is a leaf whose size is measured before layout with cosmic-text (one line, no wrapping, hinting off,
   the bundled face) and set as a fixed size. Sizes are rounded to whole logical pixels by taffy, so a 17.5 px line
   (line height 1.25 times 14 px) gives a 18 px leaf. The root fills the surface and is aligned to the start.
7. **Scene JSON.** `FILE.json` next to the PNG: `{"size": {"w", "h"}, "scale", "root": node}`, pretty-printed. A node
   is `{"type": "Row" | "Text" | <ComponentName>, "component": bool, "bounds": {"x", "y", "w", "h"}, "props", "children"}`.
   Bounds are logical pixels, absolute. A component node's bounds equal its child's. Props use the std/json mapping
   (ADR 0020): a `Length` is a number, a `Color` is `#rrggbbaa`.
8. **Render arguments.** `--props` is JSON decoded with the std/json mapping, default `{}`. Invalid JSON and a value of
   the wrong type are `E0006` with the JSON path. An unknown component is `E0007`. `--background` defaults to
   `#000000`. The PNG is RGBA with size (W times scale) by (H times scale); `--scale` multiplies at paint time only.

## Consequences
- New codes: `E0006` (props do not fit), `E0007` (no such component), `E0217` (not an element), `E0305` (missing
  prop), `E0306` (no such prop or prop set twice), `E0307` (element takes no children). Each has a golden test.
- The PNG bytes depend on the bundled font and the rasteriser, so the render goldens are tied to them.
- Not in this slice: imported or qualified component names as elements, `if`, `for` and `match` entries (#20),
  `state` and `derived` (#21).
