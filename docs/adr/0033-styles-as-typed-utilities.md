# 0033: Styles as typed utilities (Tailwind's vocabulary, not Tailwind's syntax)

Date: 2026-12-19, decided 2026-12-20 · Status: superseded by ADR 0076 (2026-12-22, implemented in M6); the
code followed this ADR until #141. Drafted by Claude, decided by the user in the M4 grilling session, 2026-12-20; implemented in M4.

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

## Amendment (2026-12-21, #111, proposed, decided by Claude, for review)
M5 adds transforms and the rest of the transition vocabulary (ADR 0067 for the transitions, ADR 0064 for the layout reuse).

- **Utilities.** `s.translate_x(n)` and `s.translate_y(n)` take steps of the 4px scale (a negative step is a direction, not
  E0514), and `s.translate_x_px(l)`, `s.translate_y_px(l)` a free length. `s.scale(percent)` is a percent about the centre
  (a negative one is 0), with Tailwind v4's `s.scale_0`, `_50`, `_75`, `_90`, `_95`, `_100`, `_105`, `_110`, `_125`, `_150`.
  `s.delay(d)` (a negative one is 0ms) and `s.delay_0`, `_75`, `_100`, `_150`, `_200`, `_300`, `_500`, `_700`, `_1000`.
  The variants `TranslateX(Size)`, `TranslateY(Size)`, `Scale(int)` and `TransitionDelay(Duration)` come after `Ease(int)`,
  before `Hover`, in the table `UTILITIES` as well.
- **Paint-only transforms.** `Computed` gains `translate: [f32; 2]` (default 0) and `scale: f32` (default 1). Both are paint
  fields of `layout_eq` and not inherited, so a transform never changes the layout, and a transform transition keeps
  `layout: reused`. The painted box of a node is its layout box under its transform: scaled about the centre of the layout
  box, then translated; a child paints under its parent's transform. Radius, borders and text size paint scaled by the
  product of the scales (`paint_scale`). An untransformed tree paints exactly as before.
- **Hit testing follows the painted box.** `hit`, `topmost`, `pointed_at`, `pressed_at`, the `node=` paths of `pointer` and
  `click`, and the crop of a `screenshot node=` use the painted box, so a translated element is hit where it is drawn. The
  scene JSON (`--json tree`) adds `"painted": {x, y, w, h}` to a node only when it differs from `bounds`, and shows
  `translate` (`["8px", "0px"]`) and `scale` (`0.95`) in `computed` when they are not the default.
- **Transition groups** are a bit set (ADR 0067): 1 colours (`transition_colors`), 2 opacity (`transition_opacity`), 4
  shadow (reserved, the field comes with M5-06), 8 transform (`transition_transform`: `translate_x`, `translate_y`,
  `scale`), 16 layout (every length field, sizes that are set included). `transition` is 7 (colours, opacity, shadow; not
  the transform, as decided in #106), `transition_all` is 31, `transition_none` is 0. A list with several transition
  utilities uses the last one ("later wins", as in Tailwind), so it is one group set at a time.
- **Delay.** A run starts at the change time plus `delay_ms`. Until then the field shows the value it had and the run is
  listed in `animations` with `progress` 0. An interrupt during the delay starts the new run, with its own delay, from the
  value shown.
- **Layout groups.** A transition of a length runs through the motion before the layout (ADR 0068), so a frame of
  `transition_all` on a length changes the layout values and runs a full layout (`layout: full`).
- **Self alignment and wrapping (#114, proposed, decided by Claude, for review).** `s.self_auto`, `s.self_start`,
  `s.self_center`, `s.self_end` and `s.self_stretch` set the cross-axis alignment of one child (`Computed` gains
  `align_self: Option<Align>`, `None` for auto; `Align` gains `Stretch`, which only `self_stretch` writes). `s.flex_wrap` and
  `s.flex_nowrap` set `wrap: bool` on a container. The variants `SelfAuto`, `SelfStart`, `SelfCenter`, `SelfEnd`,
  `SelfStretch`, `FlexWrap` and `FlexNowrap` come after `GradientTo`, before `Hover`, in the table `UTILITIES` as well. The
  bits are `ALIGN_SELF` and `WRAP`. Both are layout fields of `layout_eq` and not inherited.
- **Taffy mapping.** A child's `align_self` is taffy's `align_self` (`Start` and `End` as `FlexStart` and `FlexEnd`,
  `Center`, `Stretch`); `None` leaves it to the container's `align_items`. A container with `wrap` gets `flex_wrap: Wrap`
  and `align_content: Start`, so the lines pack from the start. Its `gap` is the gap between the lines as well: the cross-axis
  gap is set to the same value only when `wrap` is on, so nothing changes without it.
- **Scene JSON.** `computed` shows `align_self` (`"center"`, and so on) when set, and a container shows `"wrap": true` when it
  wraps.

## Amendment (2026-12-21, #117, proposed, decided by Claude, for review)

- **The prop.** `on_hover` is `fn(bool) -> ()` on every built-in element, beside `on_key` (ADR 0071). The scene shows it as
  `true`, like any function prop. A check that gives it another type is the ordinary E0301.
- **The order.** `drive_pointer` calls, for one pointer action, the nodes the pointer left (`before.hovered` without the new
  one) with `false`, deepest first, and then the nodes it entered with `true`, from the root down. The nodes are those of
  the snapshot the pointer was computed on. A path that is no longer there, or a node that is exiting, is skipped. The
  click handler of an `up` runs after these calls.
- **The same path headless and on Wayland.** The virtual pointer of the Wayland bar and the `pointer` request of the
  inspector both reach `drive_pointer`, so the order is the same on both (the sway test checks the state the handler writes).
- **Panics.** Each call is a transaction (`run_closure`): a panic undoes its state writes and is reported. A panic does not
  stop the other calls; the first error is returned, as a click handler's error is.
- **No readable hovered signal.** A handler is not given the hovered state of its node, and the program cannot read the
  pointer. Tooltips are written as `on_hover` that sets a state.
