# 0064: Paint-only frames and a text measurement cache

Date: 2026-12-21 · Status: proposed (decided by Claude, for review). Implements M4-11b (#102). Part of the M4 spec (#87),
stages 1 and 2 of cheaper frames. Stages 3 and 4 (incremental taffy, damage rectangles) stay in M5 (SPEC 13).

Amended by ADR 0078 (M6).

## Context
A hover changes the computed style of a node (ADR 0033), and the shell then laid out the whole surface again with taffy
and measured every text with the shaper, although a colour change does not move a box. The user asked for cheaper frames
before M5's animations (2026-12-20): a frame whose changes touch paint values only should reuse the layout.

## Decision
1. **Layout fields and paint fields.** `Computed::layout_eq` compares the layout fields: `padding margin gap justify items
   grow shrink width height min_width min_height max_width max_height border text_size font_weight`. The paint fields
   `background color border_color radius opacity` do not change a box. The method destructures `Computed` without `..`,
   so a new field does not compile until it is classified. A unit test changes each field alone and checks the result.
2. **The shape test and the reuse.** `kachel_ui::layout` takes the laid-out tree of the last frame (`previous`). After
   `resolve`, the new tree is compared with it node by node: the same kind, the same text of a `Text` and a `Button`,
   the same error of an error node, the same number of children, and `layout_eq` for every node with a computed style
   (a component has none and compares by kind and children). If all of it holds, the bounds of the previous tree are
   copied and taffy does not run: the pass is `LayoutPass::Reused`. Otherwise taffy lays the tree out: `Full`.
3. **Who checks the surface size.** A layout is the same only on the same surface size. The tree does not carry the
   size, so the shell passes `previous` only when the last frame was laid out at the same width, height and scale
   (`Open.laid_out_at`). After a scale change, and for the first frame of a surface or after a hot reload, there is no
   previous tree.
4. **Scene.** The per-surface scene (the snapshot's `tree` and the scene of a `SurfaceView`) gains `"layout": "full"` or
   `"reused"`, the pass of the surface's last frame, next to `frames`. The text outline of `tree` does not change.
5. **The text measurement cache.** `kachel_render::Measure` keys the size of a line by text, size (`f32::to_bits`) and
   weight. A layout measures its texts through it. It holds at most 4096 entries; when it is full it is cleared as a
   whole, so its size stays bounded without an eviction order. It counts hits and misses.
6. **Lifetime.** One `Measure` per shell, as the fonts. A hot reload builds a new shell generation, so the cache starts
   empty; nothing carries it across. `kachel render` makes a fresh one per render.

## Alternatives
- Compare the whole computed style of the previous and the new snapshot and reuse when only paint fields differ: the same
  decision, but it would not see a change in the children or the text, which the shape test sees.
- Keep the `Measure` in the `Painter` for the layout: the layout runs before the painter exists, and the measurement is
  needed by the layout alone.
- Carry the cache across hot reloads: the fonts are not carried either, so the cache would hold sizes of a font system
  that is gone.
- Damage rectangles and an incremental taffy tree: M5 (SPEC 13), decided by measurements on animations.

## Consequences
- A hover that changes only colour, background or border colour, opacity or radius reuses the layout; a hover that
  changes padding, a size, a border width or a text size runs taffy as before.
- A reused frame is laid out by the copy of the previous bounds, so its bounds equal those of a full layout. A shell test
  checks this on the hover frames of a two-button bar.
- The measurement cache is used by the full layout too (the texts of a changed tree that are measured again are hits).
- Timing (release build, `cargo test --release -p kachel-ui hover_frame_timing -- --ignored --nocapture`, median of 50
  hover frames of `examples/bar` on the devshell, CPU only): reused 29.3 µs, full 37.7 µs per frame. The frame includes the
  snapshot and the paint, which the reuse does not save, so the taffy part is the difference. The CPU use on niri while
  the pointer moves over the sample bar is to be measured by the user (ticket #102).
- Goldens: `tests/golden/inspect/paint_only_frames` shows a colour hover as `reused` and a padding hover and its leave as
  `full`. The other goldens that print the scene JSON gain the `layout` key (`full` for a first frame, `reused` for a
  colour hover) and nothing else.

## Amendment (2026-12-22, #126, proposed by Claude): popups and panels reuse their layout too
A popup and a panel are surfaces of their own (ADR 0072, 0073), but each of their frames was measured (`popup_size`) and laid
out from scratch, so a slide that changes only `translate` and `opacity` ran taffy twice per frame. Now the shape test of
point 2 applies to them: when the new tree has the layout values and the explicit `width` and `height` of the last one, the
size is kept, and at the same size and scale the bounds are copied. Release, headless, on the devshell's machine (N100): a
frame of the calendar's slide takes 1.29 ms instead of 1.61 ms (medians of three runs of 1120 frames).
