# 0070: Shadows and linear gradients

Date: 2026-12-21 · Status: proposed (decided by Claude, for review). Implements #113 (M5-06) of the motion and panels work
(#106). Builds on the wgpu SDF pipeline of ADR 0060, the style values of ADR 0062, the transitions of ADR 0067 and the
paint-only fields of ADR 0068.

The utilities are superseded by the paints of ADR 0076 (M6); how they are drawn stays.

## Context
A panel needs two paint features that the shell's bars and popups use everywhere: a box shadow that lifts an element off
its background, and a linear gradient of the background. Both must be drawn by the GPU quad pipeline (ADR 0060), must be
deterministic (the goldens are byte-identical on lavapipe, ADR 0066), and must show in the scene JSON, so an agent can read
them without a picture. The language stays minimal (ADR 0010): the features are utilities of `kachel/style`.

## Decision

1. **Utilities and values.** `s.shadow_none`, `s.shadow_2xs`, `s.shadow_xs`, `s.shadow_sm` (also `s.shadow`), `s.shadow_md`,
   `s.shadow_lg`, `s.shadow_xl` and `s.shadow_2xl` are the Tailwind v4 box shadows: `shadow_2xs` one layer
   `0 1px 0 0 #0000000d`, `shadow_xs` `0 1px 2px 0 #0000000d`, `shadow_sm` two layers `0 1px 3px 0 #0000001a` and
   `0 1px 2px -1px #0000001a`, `shadow_md`, `shadow_lg` and `shadow_xl` two layers each, `shadow_2xl` one layer
   `0 25px 50px -12px #00000040`. A layer is `x y blur spread colour`. `s.shadow_color(c)` replaces the colour of every
   layer of the shadow before it (the same order rule as every utility: a shadow written after it has its own colour).
   `s.bg_linear_to_t` to `s.bg_linear_to_tl` give the eight directions (0 is up, then clockwise). `s.from(c)`, `s.via(c)`
   and `s.to(c)` are the stops at 0 %, 50 % (only when written) and 100 %; a missing `from` or `to` is transparent. The
   stops are written after the direction, and a stop with no direction before it is ignored.

2. **The blur.** A shadow of a rectangle is the rounded rectangle moved by the offset, grown by the spread (the corner
   radius grown by the spread, at least 0). Its coverage at a pixel is `0.5 - 0.5 erf(d / (sigma sqrt 2))` with `d` the
   signed distance to the shadow rectangle and `sigma = blur / 2`: the CSS blur radius is twice the standard deviation of
   the Gaussian. A blur of 0 is the hard edge of a rectangle (the coverage of `Rect`). `erf` is the polynomial of
   Abramowitz and Stegun 7.1.26 (error below 1.5e-7), so the output does not depend on the driver's `erf`, which WGSL does
   not have. The quad covers the shadow rectangle grown by 1.5 blur on every side, 3 sigma of the Gaussian.

3. **Not under the element.** The coverage is multiplied by `1 - coverage(element)`, the element's rounded rectangle:
   CSS box shadows are outside the border box, and a transparent background would otherwise show the shadow through it.

4. **Layer order.** The layers are drawn last first, so the first one is on top, as in CSS: `shadow_sm`'s `1px 3px` layer
   covers its `1px 2px -1px` one. Shadows are drawn before the background, the background (or the gradient) before the
   border, all in one paint order of the box.

5. **Gradient line.** The direction vector is a unit axis for a side (`(0, -1)` up, `(1, 0)` right, ...). For a corner
   `(sx, sy)` it is `normalize(sx * h, sy * w)`, the CSS rule: the 50 % line runs through the two other corners. The
   gradient length is `|w d.x| + |h d.y|`, and the position of a pixel is `t = dot(p - centre, d) / length + 0.5`, clamped
   to 0 to 1. The direction and the length are computed on the CPU, in device pixels.

6. **OKLab in the shader.** Each stop is converted on the CPU to premultiplied OKLab `[L a, a b, b a, alpha]` (the sRGB
   decoding, the LMS matrices of Björn Ottosson), the mix between two stops is linear on those four values in the shader,
   and the result is converted back with the inverse matrices and the sRGB encoding. The output is premultiplied, as the
   pipeline expects. This is the same mixing as the colour transitions (ADR 0067), so a gradient and a transition of a
   colour agree.

7. **Instance layout.** A quad instance is eight vectors (128 bytes, up from 64). The first four are unchanged: the
   rectangle, the hole, `params` and the colour. `params.w` is the kind: 0 for a rectangle or a border (the code of
   ADR 0060, byte for byte, so every existing golden stays the same), 1 for a shadow, 2 for a gradient. The shadow uses
   `params` for its radius, sigma and the element's radius, and `extra[0]` for the element's rectangle. The gradient uses
   `extra[0]` for the direction, the length and whether there is a middle stop, and `extra[1..3]` for the stops.

8. **Transitions.** The shadow is a field on the shadow group (bit 4, which `transition` and `transition_all` already cover)
   and `s.transition_shadow` names it. Its value is the list of layers. The layers pair up by index: their offset, blur and
   spread interpolate numerically, their colours in OKLab, and a layer that one side lacks is the other side's layer with a
   transparent colour (CSS). The gradient stops are three colour fields on the colour group, so a change of a stop fades.
   A change of direction jumps, as an angle has no meaningful interpolation here. No driver (spring or tween) can name the
   shadow: it is a transition only.

9. **Scene JSON.** `computed` shows `shadow` (`[{x, y, blur, spread, color}]`) when set and `gradient`
   (`{direction, from, via, to}`) when set, with `via` only when written. The direction is named `to_t` to `to_tl`.

10. **Left out.** Grid, blur filters (`filter: blur`), rings (`ring`), radial and conic gradients, and gradient direction
    transitions stay out. A ring is a border with a spread in CSS; a radial gradient needs another shader path with its own
    golden; a filter blurs the content, which the pipeline does not render. Each can come later as its own ADR.

## Consequences
- The quad instance is twice as large. The stride is a constant (`QUAD_STRIDE`) and the vertex attributes are eight; the
  solid path is unchanged, and the goldens of rectangles and borders are byte-identical.
- The shadow's `erf` is a polynomial, so its output is the same on every driver; a golden pins it.
- A gradient or shadow adds one quad per layer or stop set; the paint-only frame (ADR 0064) is unaffected.
- The shadow colour and the gradient stops apply wherever they are written in the list, as Tailwind's variables do: the
  fold applies them after every other utility (amended at the merge of #113).
