# 0085: `record` shows agents an animation over time

Date: 2026-12-23 · Status: accepted (decided by the user in the M8 grilling session). To be implemented in M8. The points
under "Details" are proposed (decided by Claude, for review).

## Context
One screenshot does not show motion. The sample bar's date faded out on the wrong side of the clock and its golden recorded
that as expected; popups and panels listed `animations` that were never painted (#125). SPEC 11.5 held the idea of a `record`.

## Decision
1. **An inspector method `record` and a tool of `kachel mcp`.** It does an action (a click, a key, setting a state) and captures until
   everything rests.
2. **Two results.** A film strip: one PNG with the frames in a grid, each with its time, cropped to the region that changes. The
   course as JSON: position, size, opacity and gliding shader parameters of each moving element over time.
3. **Only on a fake clock**, so headless. It is repeatable and hits every moment exactly.
4. **12 frames by default, spread evenly over the motion, at most 48.** `for=2s` records a fixed time instead; a shader that reads the time
   needs it, because it never rests.
5. **No automatic findings yet**, such as "element jumps": they would report wanted jumps as defects. They wait for experience.

## Details (proposed)
- On a running shell with a real clock `record` is refused with a diagnostic of its own.
- A motion that does not rest within the limit of `settle` ends with the diagnostic of `settle` (E0032).
- The first frame is the one before the action, the last one the frame at rest.

### Built (#187)
- `for` is a whole number of ms or a text `150ms`/`2s`, more than 0 and at most 60 s, else `invalid`. With it `record` steps
  until the fake clock is `for` ms after the recording starts, sampling after each step, and does not wait for rest (no E0032).
- The course (`course`, in the answer beside `changed`, `[]` when nothing changed) is built from the nodes of each sample, read
  from the shell's trees (`place`), not from the scene JSON: the painted box, `folded` opacity, and the shader and effect
  arguments. A shader argument is taken from the motion while it runs, else from the `paint` prop (`paint_prop`), so it has
  a value at rest. An element is listed when its box relative to its parent changes, when an argument or its opacity changes, or
  when it appears or leaves while its parent stays (what is inside a closing popup is not listed); its identity is `ident` with its surface. Values are rounded to 3 decimals. A popup or panel is listed on its own surface only, not where it stands in the tree of its
  parent; an element without a size is not listed.
- `png=false` draws nothing: no `surfaces`, `png`, `w` or `h`; `changed` is whether the course has an entry or two draw lists differ (a colour that eases). The CLI needs
  `--out` for a record unless `--json` or `png=false` is given.
- The MCP tool `record` answers the image block, then the JSON without `png`, as text.

### Built (#186)
- `record` is an inspector method (`kachel inspect record`, the film strip; `kachel mcp` gets its tool in #187). Its
  parameters are checked before the action: `do` (`click`, `key`, `pointer`, `state.set`) and `frames` (2 to 48, 12 by
  default) are `invalid` otherwise. The refusal on a real clock is E0036 and comes before the action.
- `clock.advance settle=true` on a real clock at rest is refused with E0014 (it answered `advanced: 0`), and `record` shares
  the loop of `settle` (`settle_with`).
- Samples: the frame before the action, the frame after it, then one per `FRAME_MS` step until rest. Past 512 samples every
  second one is dropped and the step doubles; the frame at rest is always kept. A sample holds the draw list of each surface,
  and the pictures are drawn only for the chosen frames, at the end. The last cell of a strip
  is the same picture as a `screenshot` at rest (`tests/film_strip.rs`).
- Choice: sample 0, then the sample nearest to each even share of the rest time, the last one at rest. A tie takes the later
  sample. A sample is taken once, so a short motion gives fewer frames.
- The film strip: the crops are the boxes of the changes per surface, in the order the surfaces were opened (the `tree` order
  of a shown surface), 8 logical px around them. The labels use a 5x7 glyph table in the code (`strip.rs`), drawn at 2x. When
  the longer side is over 2000 px, the crops are reduced by the smallest integer factor that fits (a box filter).
- The region in the answer is in logical px from the corner of the surface's content, so that it can be read against `tree`: the
  margin of a popup's effect is negative (ADR 0083).

### Not built yet (#187)
- `for=2s` (a fixed time for a shader that reads the time, which never rests) and the course as JSON (position, size, opacity
  and gliding shader parameters per moving element).
- The MCP tool (#187). The CLI waits up to 120 s for a `record` answer; the MCP tool needs the same read timeout.

## Consequences
- Defects that appear only on niri are not seen. Recording a live shell is a later step.
