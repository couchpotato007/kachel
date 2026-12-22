# 0078: A retained render tree, later on its own thread

Date: 2026-12-22 · Status: accepted (decided by the user in the M6 grilling session). Amends ADR 0064 and ADR 0075. The render
tree is built in M6, the thread in M7. The points under "Details" are proposed (decided by Claude, for review).

## Context
Drawing already runs on the GPU (ADR 0037, ADR 0060). The CPU time of an animation is spent before that: a frame of the
calendar's slide takes about 1.3 ms headless, half of it folding the styles and stepping the motion of whole trees that did not
change. On the user's niri it is about 2.2 ms a frame and 11.6 % CPU; the share of the presents there is not known. A slow
event handler also stops every animation, because program and frames share a thread.

Pleamar (looked at on 2026-12-22, commit 1214261) shows the model: its springs run on the CPU, in a render thread that owns
them and never waits for the program. The GPU only paints.

## Decision
1. **M6: a retained render tree.** The program's tree hands targets, motions and modifiers to a render tree of plain data. The
   render tree owns layout, motion, modifiers and hit testing. A frame computes only what moves; it runs no program code and
   folds nothing again.
2. **M7: the render tree gets its own thread,** so that motion, hover and press feedback go on while program code is busy.
3. **Springs are not computed in shaders.** The CPU has to start every frame anyway, and layout, hit testing and the inspector
   need the shown values.
4. **Budget, on the user's niri:** the sample bar idles at 0.0 % CPU and stays at about 24 MB VmRSS; the calendar's slide stays
   under 5 % CPU. The cost of the presents is measured first. If it rules out the 5 %, the budget goes back to the user.

## Details (proposed)
- The render tree holds no program values and no closures. An event that has a handler goes back to the program as a node
  identity, so that M7 can move the tree to a thread without changing its interface.
- Incremental layout and damage rectangles stay deferred (ADR 0075), until a measurement on the render tree asks for them.
- Headless runs stay deterministic: the render tree advances on the fake clock.

## Consequences
- Folding (`style.rs`), motion state and the frame path of `kachel-ui` are rebuilt around the render tree.
- Program and render tree hold the texts and props of the nodes twice; the memory budget covers this.

## Measurement before the render tree (M6-00, #131)
Three runs of `scripts/panel-motion.sh BIN wayland` (40 cycles each) on the user's niri (Intel Iris Xe), release binary at
d9ef3f0 (contains #128), 2026-12-22. Medians of the three runs, slide frames (about 1 050 per run):

| run | cpu_us | present_us | build_us | bar presented / skipped | frames/s | cpu % |
|-----|--------|------------|----------|-------------------------|----------|-------|
| 1   | 1683   | 939        | 667      | 1042 / 8                | 45.2     | 11.59 |
| 2   | 1598   | 936        | 585      | 1049 / 5                | 44.9     | 11.16 |
| 3   | 1624   | 921        | 614      | 1037 / 2                | 44.1     | 10.83 |

- The presents are about 57 % of a slide frame (0.93 of 1.62 ms); the rest of the frame (`build_us`) is about 0.62 ms.
- The frames account for about 7.3 % of a core (1.62 ms at 45 frames a second); the other 3.9 % of the 11.2 % are spent between
  frames, mostly answering the script's inspector requests (`find`, `click`, `pointer`), which a real pointer does not cause.
- With `build_us` near zero the presents alone are 0.93 ms at 45 frames a second, about 4.2 %: the 5 % budget is reachable only
  just, and only if little else runs. In the sample bar the bar is presented in almost every slide frame, because its date glides
  with the calendar; a slide that only moves the panel presents one surface, about half of that (about 2.1 %).
- Verdict (Claude): 5 % is reachable for a slide that moves one surface, once the render tree brings `build_us` near zero; it is
  not reachable while two surfaces present in every frame unless the presents get cheaper too. The budget goes back to the user
  (#131).
- **Decided by the user (2026-12-22):** the budget stays 5 % CPU, for a slide that moves one surface. In the sample bar the date
  therefore no longer glides with the calendar (M6-13, #144).
