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

## Consequences
- Defects that appear only on niri are not seen. Recording a live shell is a later step.
