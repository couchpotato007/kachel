# 0023: Element set, control-flow children and error placeholders

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-19)

`Button` and the style properties are superseded by ADR 0076 (M6).

## Context
M2 ticket #20 completes the static element tree: `if`, `for ... key` and `match` as children, the built-in elements
`Column`, `Box` and `Button`, and an error placeholder for a component that panics while it is built (ADR 0009 point 5).
ADR 0022 fixed the first slice. The work order fixes the grammar, the element props and the placeholder shape; this ADR
records the details it left open. Tickets #21 (reactive props and children) and the inspector ticket build on it.

## Decision
1. **Control-flow children.** An element's children are a list of `Child` (in `kachel-ir`): an element expression, or
   `if` (branches and `otherwise`), `for` (pattern, iterable, key, body) or `match` (scrutinee and arms, each with a
   child). The interpreter evaluates children in one place, `children`/`child` in `interp.rs`, which #21 turns into a
   reactive region. A `for` item's key is evaluated after its pattern binds, and each key must differ from the others.
2. **Grammar errors.** Parser codes: `E0112` a `for` child without `key`; `E0113` a property inside `if`, `for` or
   `match`. Inside control flow a bare name is a child, since no element prop is in scope there. Sema requires the key to
   satisfy `eq` and `hash` with the existing constraint diagnostics.
3. **Duplicate keys.** Two items with the same key panic with `E0508` when the children are evaluated, so the
   component that contains the `for` becomes its error placeholder (point 6).
4. **Built-in elements and props.** Defaults are in the lowered element, in declaration order:
   - `Text { text: string (required), color: Color = #ffffff, size: Length = 14px }`, no children.
   - `Row { spacing = 0px, padding = 0px, align: Align = Center }` and `Column { spacing = 0px, padding = 0px,
     align = Start }`: children along the main axis (`spacing` as the gap); `align` is the cross axis.
   - `Box { padding = 0px, background: Color = #00000000, radius = 0px, align = Start }`: children stacked like a
     `Column` with no spacing; a background of alpha 0 is not painted.
   - `Button { text (required), active: bool = false, on_click: fn() -> () (optional), color = #ffffff,
     background = #333333, active_background = #5e81ac, padding = 4px, radius = 4px, size = 14px }`, no children.
     `on_click` is type-checked and stored; the scene shows it as `true`. It is not called yet (inspector ticket).
   - Every element takes `width` and `height: Length`, optional. An optional prop that is left out is absent from the
     node's props and from the scene JSON.
5. **`Align`.** A prelude enum `Start | Center | End` (SPEC 8), in declaration order. The interpreter reads it by tag.
   A consequence: the prelude's symbols are listed by `kachel query` (the golden for `symbols_directory` changed).
6. **Error placeholder.** A component instance catches a panic while its props are computed (its defaults), while its
   body runs, and in the instance's own subtree that is not inside a deeper instance. Its node is replaced by an
   `Error` node: `{"type": "Error", "component": false, "props": {"component", "code", "message", "at"}, ...}` with `at`
   as `file:line:col`. Paint: background `#bf616a`, white text `Name: CODE` at 12px, sized from the text. The panic is
   printed on stderr (JSON with `--json`) and `kachel render` still writes the PNG and JSON and exits 0. A root that
   panics is an error node that fills the surface.
   In `kachel run` it is printed as it happens, and is in `logs`, as is the panic of a callback (#403): a shell runs until it is
   ended from outside, so it was never printed at the end of the run. The exit code of a run that ends by itself stays 101.
   A failure of a binding counts only when the tree has settled and the binding is still there (#404): in the flush in which
   `if option.is_some(x) then` turns false, `option.unwrap(x)` in its branch runs once more, and so does `xs[i]` in an item of a
   `for` whose list got shorter; both are gone before they can fail the component.
7. **Component defaults move into the instance.** The lowered element carries only the props given. The instance fills
   the others by calling their default functions (`root_props`), so a panicking default replaces its own component and
   not the caller.
8. **Root size and qualified names (carried over from #19).** A root element without `width` or `height` takes the
   surface in that dimension (its bounds are the full `--size`). `pkg.Name { ... }` names a `pub` component of an
   imported package: `E0201` for an unknown package name, `E0217` for a name that is not a component of it, `E0208` for
   one that is not `pub`. The export lists each component's props with whether each has a default.
- Text sizes below 1px are laid out and painted at 1px: the text layout needs a line height above zero.
- A failing scope releases the bindings, memos and regions it owns with its tree; its props and `state` cells stay until it
  is destroyed.
- A group whose later child fails destroys the children it built before that child.

## Consequences
- New codes: `E0112`, `E0113` (parser), `E0508` (run time). Each has a registry entry and a golden test.
- `E0307`'s explain text now says `Row`, `Column` and `Box` take children.
- Render goldens changed: the root fills the surface (`defaults`, `row_text`, `nested`, `props`), and the scene JSON of
  a `Row` now lists its `align` prop.
- A `Button`'s size is its label plus twice its `padding`; a `Box` aligns its children by `align` along the cross axis.
- Limit: a panic while the parent's own children are evaluated (a prop of a `Text` inside a `Row`) belongs to the
  parent's body, so its component is the placeholder. Only component instances are boundaries.
