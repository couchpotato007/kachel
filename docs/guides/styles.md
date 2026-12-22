# Styles

Spacing and colors as typed utilities for the `style` property of every element.

## Styles (`kachel/style`)

`import "kachel/style" as s` gives typed utilities for the `style: [Style]` prop of every element (ADR 0033, ADR 0062;
reference: `kachel doc kachel/style`). Spacing (`p px py pt pr pb pl`, margins `m mx my mt mr mb ml`, `gap`) takes steps of a 4px
scale, so `s.p(2)` is 8px; `_px` forms take a `Length` (`s.p_px(7px)`); a negative step panics (`E0514`). `s.bg(c)` and
`s.fg(c)` set background and text color. The palette is Tailwind v3's (`s.slate_800`, `s.white`, `s.transparent`):
ordinary `Color` values. A theme is an ordinary package of `Color` and `[Style]` constants; there is no theme mechanism. Layout: `s.justify_start|center|end|between` set the main axis of a `Row`, `Column` or `Box`,
`s.items_start|center|end` the cross axis (a `Row` starts with `items_center`, the others with `items_start`). `s.grow`, `s.grow_0`, `s.shrink`, `s.shrink_0`
set the flex factors of a child; a `Box` with `s.grow` is a spacer. Sizes `s.w`, `s.h`, `s.min_w`, `s.min_h`, `s.max_w`,
`s.max_h` take steps or `_px` lengths (`s.max_w_px(20px)`). Containers in the scene JSON show `direction`, `gap`,
`justify`, `items`. Later utilities win; the scene JSON lists each node's `style` with `overridden` marks and its
`computed` values. Styles are values: bundle them in `let`s and combine them with `array.concat`.

Borders take pixels, not steps: `s.border` is 1px, `s.border_0`, `s.border_2`, `s.border_4` and `s.border_8` the widths,
`s.border_x` (`border_y`, `border_t`, `border_r`, `border_b`, `border_l`) one or two sides, `s.border_px(3px)` a free width.
`s.border_color(c)` sets the color; without it the border has the text color of the element. `s.rounded_xs` to
`s.rounded_full` are Tailwind v4's radii (`s.rounded_px(5px)` is free). `s.text_xs` to `s.text_3xl` set the font size;
`s.font_normal`, `s.font_medium`, `s.font_semibold` and `s.font_bold` the weight (from 600 the bold face). `s.opacity(50)`
paints the element and its children at half strength; outside 0 to 100 it panics (`E0515`). The text color (`fg`), the text
size and the font weight pass from a parent to its children when the child does not set them; without a utility above,
the root defaults (white, 14px, 400) apply. `inherited` in the scene JSON lists the values that came from a utility.
`s.hover([...])` and `s.pressed([...])` take a list of utilities that apply while the pointer is over the element, or
presses it; they fold in place (a later utility still wins) and may nest. Program code cannot read this state: the
inspector drives it (`pointer`), and the scene JSON shows each node's `hovered` and `pressed`.

Transforms are paint only (#111): `s.translate_x(n)` and `s.translate_y(n)` move the element by steps of the 4px scale
(`s.translate_y(-1)` lifts it 4px), `s.translate_x_px(8px)` and `s.translate_y_px(-2px)` by a free length. `s.scale(percent)`
and `s.scale_50`, `_75`, `_90`, `_95`, `_100`, `_105`, `_110`, `_125`, `_150` scale it about its centre (Tailwind v4's values;
a negative percent is 0). The layout does not move: the element is painted and hit-tested where it is drawn, so a click on a
translated button needs its painted place, and the `painted` box of the scene JSON shows it when it differs from `bounds`.
`computed` shows `translate` and `scale` when they are not the default. Children paint under the transform of their parent.
A transition of a transform is in the `transform` group (see `docs/guides/motion.md`).

Shadows and gradients are paint only too (#113, ADR 0070). `s.shadow_none`, `s.shadow_2xs`, `s.shadow_xs`, `s.shadow_sm`
(also `s.shadow`), `s.shadow_md`, `s.shadow_lg`, `s.shadow_xl` and `s.shadow_2xl` are Tailwind v4's box shadows, one or two
layers of black at 5 to 25 %. A shadow is drawn outside the element's box and under its background: nothing of it shows
under the element. `s.shadow_color(c)` sets the colour of every layer, wherever it is written in the list
(`s.shadow_lg, s.shadow_color(#2563eb80)` for a soft blue one). `s.bg_linear_to_t`, `_tr`, `_r`, `_br`, `_b`, `_bl`, `_l` and
`_tl` make the background a linear gradient towards that side or corner. Its stops follow the direction: `s.from(c)` at
0 %, `s.via(c)` at 50 % (only when written) and `s.to(c)` at 100 %. A missing `from` or `to` is transparent, so `s.from(c)`
alone fades to nothing. The stops are mixed in OKLab, premultiplied by alpha, as the colour transitions are. A gradient
replaces the background colour. `computed` shows `shadow` (its layers) and `gradient` (its direction and stops) when set.

```kachel check
import "kachel/style" as s

component Panel()
  Box { style = [s.p(4), s.rounded_lg, s.bg_linear_to_r, s.from(s.sky_500), s.via(s.white), s.to(s.violet_600), s.shadow_md, s.shadow_color(#00000040)] }
end
```

```kachel check
import "kachel/style" as s

component Lift()
  Button { text = "lift", style = [s.p(2), s.translate_y(-1), s.scale_95, s.bg(s.slate_700)] }
end
```

`s.self_start`, `s.self_center`, `s.self_end` and `s.self_stretch` align one child on the cross axis of its container, whatever
the container's `items` say (CSS `align-self`; `items_*` is the default for every child). `s.self_stretch` fills the cross
axis (the height in a `Row`, the width in a `Column`) unless the child has its own size there. `s.self_auto` gives the choice
back to `items`, the default. `s.flex_wrap` lets a `Row`, `Column` or `Box` continue on the next line when its children do
not fit, and `s.flex_nowrap` (the default) keeps them on one line. With `flex_wrap` the `gap` applies between the lines too.
The scene JSON shows `align_self` on a child that has one, and `wrap` on a container that wraps.

```kachel check
import "kachel/style" as s

component Tags()
  Row { style = [s.flex_wrap, s.gap(1), s.w_px(120px), s.items_start],
    Box { style = [s.w(10), s.h(10), s.self_end, s.bg(s.red_500)] },
    Box { style = [s.w(10), s.h(20), s.self_center, s.bg(s.blue_500)] },
    Box { style = [s.w(10), s.self_stretch, s.bg(s.green_500)] },
  }
end
```

```kachel run
import "kachel/style" as s
import "std/array"

let card = [s.p(2), s.bg(s.slate_800)]

pub fn main()
  print(array.concat(card, [s.gap(1)]))
end
```

```output
[P(Steps(2)), Bg(#1e293b), Gap(Steps(1))]
```
