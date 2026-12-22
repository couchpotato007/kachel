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
4. **Budget, on the user's niri:** the sample bar idles at 0.0 % CPU and stays at about 24 MB VmRSS (26 MB measured in M6-13); the calendar's slide stays
   under 5 % CPU. The cost of the presents is measured first. If it rules out the 5 %, the budget goes back to the user.
   For M6 the user raised it to 7 % (2026-12-22, #144).

## Details (proposed)
- The render tree holds no program values and no closures. An event that has a handler goes back to the program as a node
  identity, so that M7 can move the tree to a thread without changing its interface.
- Incremental layout and damage rectangles stay deferred (ADR 0075), until a measurement on the render tree asks for them.
- Headless runs stay deterministic: the render tree advances on the fake clock.
- A surface is drawn for one of three reasons (#143):
  1. **Program:** a binding of its tree changed. The program hands over the shape of the tree and the data of the changed nodes;
     the render tree folds the styles, starts or keeps the runs, lays out and paints.
  2. **Restyle:** the pointer, the press or the focus changed the look. The render tree does the same with the nodes it has; the
     program is not asked. A hover without a handler never reaches the program.
  3. **Motion:** only time has passed. The running values are moved in place: no fold, no copy, no program. The last layout is
     reused when no layout value moved.
- A surface that has none of the three is not drawn and has no entry in the frame log. A panel that slides in does not draw its
  bar; the bar only follows the values its panel shows, because a panel that closes early leaves from them.
- After an event handler has run, every surface gets a program frame: the handler may have written a state that no node shows, and
  the inspector reads the states from the facts of that frame.

## Consequences
- Folding (`style.rs`), motion state and the frame path of `kachel-ui` are rebuilt around the render tree.
- Program and render tree hold the texts and props of the nodes twice; the memory budget covers this.

## Measurement with the render tree, headless (M6-12, #143)
`scripts/panel-motion.sh BIN headless 8` on the user's machine, release binaries, two runs each, 2026-12-22. 224 slide frames per
run; the headless present costs nothing, so `cpu_us` is the work of the frame itself:

| binary | cpu_us median | cpu_us p95 | cpu_us max |
|--------|---------------|------------|------------|
| before M6-11 (fb7137d) | 753 / 748 | 1061 / 998 | 1945 / 1922 |
| after M6-12 (81c9738) | 24.4 / 24.4 | 303 / 300 | 1375 / 1374 |

The slow frames that are left are program frames (opening and closing the panel). The bar was still drawn in every slide frame, as
its date glided with the calendar until #144.

## Measurement with the render tree, on niri (M6-13, #144)
The user's niri (Intel Iris Xe), release binaries, 2026-12-22, `scripts/panel-motion.sh BIN wayland 15`, the two binaries in turn, both
with the bar of #144 (its date does not glide):

| binary | cpu_us median | present_us median | build_us median | bar presented / skipped | cpu % |
|--------|---------------|-------------------|-----------------|-------------------------|-------|
| before M6-11 (fb7137d) | 2191 / 2045 | 1358 / 1253 | 827 / 585 | 201 / 194, 206 / 192 | 13.1 / 11.8 |
| M6-13 (7ec2547) | 1244 / 1250 | 1129 / 1133 | 111 / 109 | 15 / 43, 15 / 45 | 7.5 / 7.6 |
| and shaped texts kept | 1074 / 1038 | 956 / 925 | 110 / 104 | 15 / 42, 15 / 44 | 7.0 / 6.8 |
| and one buffer for the quads | 915 / 921 | 798 / 801 | 110 / 110 | 15 / 44, 15 / 43 | 6.5 / 6.6 |

The last two rows are from a later series of runs; in an earlier one the build with the shaped texts took 7.2 / 7.4 %, so a run
varies by about half a point.

- A panel that leaves no longer makes its bar run (#144), so the slide presents one surface, in both directions.
- Idle, with all of it: 0.0 % CPU, 26.1 to 26.3 MB VmRSS (`scripts/idle-memory.sh BIN 2 wayland`).
- **7ec2547 was over the 5 %.** Fewer inspector requests did not change that (7.4 %). What was left was the present of one surface: about
  1.13 ms at 47 frames a second. Its parts, from a build with timings (means of about 415 frames, 36 texts): shaping the texts 0.22 ms,
  preparing their glyphs 0.20 ms, encoding 0.17 ms, submitting 0.41 ms, taking and presenting the surface texture 0.12 ms.
- **Decided by the user (2026-12-22):** shaped texts are kept between frames, and the budget for M6 is 7 % CPU. A panel drawn once into a
  texture that only moves is the next step if the budget is to go down again; it belongs with the render thread (M7).
- The renderer keeps the shaped texts of the last frames (`ShapedTexts`): the key is the text, its size, line height and weight, not
  its position or colour. Above 256 texts only those of the last frame stay.
- The quads of a frame are in one vertex buffer, each step draws its range. Before, each step made its own buffer.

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
- **Decided by the user (2026-12-22):** the budget stays 5 % CPU, for a slide that moves one surface (raised to 7 % for M6 after
  the measurement above, #144). In the sample bar the date
  therefore no longer glides with the calendar (M6-13, #144).
