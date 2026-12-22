# 0075: Incremental layout and damage rectangles are deferred

Date: 2026-12-22 · Status: accepted (decided by the user). Implements #126 (M5-19) of the M5 spec (#106); stages 3 and 4 of
ADR 0064.

Amended by ADR 0078 (M6).

## Context
The M5 spec said: over 2 ms a frame or over 5 % CPU on the calendar's 60 Hz slide with hover, M5 builds incremental taffy (dirty
nodes) and damage rectangles; otherwise both are deferred. `scripts/panel-motion.sh` measures it from the frame log
(`KACHEL_FRAME_LOG`), 40 cycles per run, medians of three runs:

| | CPU per slide frame, median | p95 | CPU of the process |
|---|---|---|---|
| headless, N100, before panels reused their layout | 1.61-1.63 ms | 2.1 ms | - |
| headless, N100, with the reuse (ADR 0064 amendment) | 1.29 ms | 1.7 ms | - |
| the user's niri, real GPU, with the reuse | 2.21-2.25 ms | 4.9-5.0 ms | 11.6-11.7 % |

Both thresholds are exceeded on niri. But 977 to 980 of about 1020 panel layouts there were already reused, and headless the size
and the layout of the panel together take 0.02 ms of a frame. The time is in folding styles, stepping the motion, copying
trees and, on Wayland, presenting: every frame of a panel presents its bar too.

## Decision
1. Incremental taffy and damage rectangles are deferred, against the rule of the spec (the user, 2026-12-22): taffy is not where
   the time goes, and damage rectangles mostly save work of the compositor and the GPU, not CPU time of kachel.
2. #128 (M5-19b) takes the measured costs instead: an unchanged surface is not presented, the content of a popup or panel is
   folded once, and the frame log shows the presents apart. It is measured again with the same script.

## Consequences
- A change of a layout value during an animation (`transition_all` on a size) still lays the whole surface out each frame.
- If the numbers of #128 are still over the thresholds, the split of the frame log decides what is next.

## Amendment (#128, 2026-12-22, proposed by Claude): unchanged surfaces are not presented
1. A drawn surface is not presented when its draw list equals the last one at the same size and scale, its own motion does not
   run, and no move or resize waits for a commit. Its `frames` count does not grow; its scene is updated all the same.
2. The runs of a popup or panel belong to its own surface and no longer make the surface that holds it running. A leaving one
   still does: its exit is a ghost of the holding surface (ADR 0069), whose frames keep the exit going.
3. The copy kept of a node that may leave has no popup or panel content; a leaving one shows the last frame of its surface.
4. The content of a popup or panel is still folded with the holding surface too: leaving that out removed `computed` and
   `style` from its nodes in that surface's tree (18 goldens), which agents read.

Calendar slide, N100, release, headless (presents cost nothing there), range of the medians of three runs of 1120 frames:

| | CPU per slide frame, median |
|---|---|
| before (frame log only) | 1.29-1.30 ms |
| unchanged surfaces not presented | 1.32-1.37 ms |
| and without the content in the copies | 1.25-1.26 ms |

In the sample bar no present is saved: the date in the bar glides for the same 200 ms as the calendar, so the bar does
change in each of these frames. A bar that stands still beside an opening panel is not presented at all. On headless sway (lavapipe, one run)
the presents are 1.39 ms of 3.16 ms per frame.

On the user's niri (2026-12-22, three runs): median 1.98-2.27 ms per slide frame, p95 4.9-5.0 ms, 11.1-11.8 % CPU. These runs
logged no `present_us` and no `presented`, so the binary was one from before #128: they repeat the numbers above and say nothing
about this change. The user left it at that and leaves the topic for later; both thresholds stay exceeded on niri, and what
the presents cost there is not known.
