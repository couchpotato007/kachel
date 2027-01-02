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
   For M6 the user raised it to 7 % (2026-12-22, #144). **Decided by the user (2026-12-23, #182):** 7 % stays the budget for M7
   (measured: 6.96 %), and the memory of M7 on niri is accepted: 47.2 MB for the bar that takes 43.7 MB with M6 (ADR 0079).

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

## Details of the render thread (M7, proposed)
Decided by Claude in M7-01 (#166) for review, except where #151 is named.

**Who owns what**
- The *program side* owns the runtime with its signals, sources and timers, the program's tree, the facts, the handlers, the
  inspector's socket, the hot reload and the revision. On a display it stays on the main thread.
- The *render side* owns the surfaces and their backend, the render trees, layout and fonts, motion, modifiers, pointer, press and
  focus, hit testing, the places of popups and panels, the frame log and the GPU. On a display it is a thread of its own with its
  own event loop, which also owns the Wayland connection.
- Neither side holds a reference into the other. They exchange two enums, `ToRender` and `ToProgram`, whose types are `Send`; a
  test of the build checks that.

**Program to render**
- `Commit`: everything one turn of the program changed, applied as a whole between two frames: bars opened and closed, and per
  scope the shape of its tree with the data of the changed nodes. It carries a number, the generation of the program, and the
  number of the last event the program has handled. Commits are applied in order and none is left out, because a node without
  data keeps what the commit before gave it; several that wait are applied before one frame.
- `Outputs` (sizes of the outputs, when a fake or niri reports them), `Tick` (the fake time, only on a fake clock), `FrameDue` (the
  frame that `NextFrame` asked for is due), `Ask` (a question of the inspector, which gets one answer), and `Stop`. A thread is
  also told the loop of the program to wake (`Attach`), once per generation, because each generation has a runtime of its own.
- The tree of a bar is built before the backend answers whether it opened the bar, so E0016 is printed after the components of the
  bar have run once.

**Render to program**
- `Event`: a number, the surface, and what happened to which node: `Click`, `Hover` (entered or left), `Key` (the press and the
  nodes with an `on_key` from the focus to the root; the program calls them in this order until one returns `true`), `Dismiss`.
- `Outputs`, `Opened` (a bar is open: the first one opens the inspector's socket and starts the watch of the project), `NextFrame` (a
  motion runs and the backend does not pace it), `Refused` (a bar the backend did not open), `Left` (nodes whose `exiting` has
  ended, so that the program drops their facts; it names the commit it was sent after, so a node that a later commit brought
  back keeps its facts), `AllShown` (every surface of the generation has shown a frame), `Presented` (once, for the memory release of ADR 0058), `Failed` (an error of the renderer, which ends the run with its
  code), and `Answer`.

**Events**
- A node is named by its identity and its *birth*, a number the program gives a node when it appears. When the event is delivered
  and no node has that identity and birth, the event is dropped (#151). An identity that was used again is another birth, so
  a queued click never reaches an element the user did not see.
- The handler that runs is the node's handler at the delivery, with the values of that moment, not a copy from the click.
- `on_hover` calls are queued as they happen, entered and left in pairs. Moves that change no hovered node send nothing.
  A node that is removed or leaving while the pointer is over it gets no `on_hover(false)` (#182): its state belongs in the
  removed component itself.
- Which popups and panels a press outside, an `Escape` or a lost focus dismisses is decided on the render side, from the surfaces that are
  shown. While a dismissal is on its way, the popup is not asked again and consumes no further press. The commit that names the
  event as handled ends that, so a popup that stays open can be dismissed again.
- An `Escape` dismisses only when no `on_key` took it: the `Key` event names the popup, and the program decides.

**Frames**
- The render thread makes the connection to the display itself, so a backend need not be `Send`. Its loop waits for the display and
  for the program; the program's loop is woken by a ping after the messages are in its queue (M7-03, #168).
- The render side never waits for the program. A commit that arrives while a surface cannot take a frame is applied to the
  render tree at once and shown with the next frame; the program does not hand it over again.
- After a handler the program refreshes its facts itself; it needs no frame of a surface for it. This replaces the last point of
  the details above.
- The time of a motion is the clock of the render side: the monotonic clock on a display, the last `Tick` on a fake clock. A run
  started by a commit starts at the frame that first shows it.

**Headless**
- Headless runs have no second thread. Both sides live on one thread and exchange the same messages in turns: the program settles
  and commits, the render side applies, draws and answers with events, and this repeats until neither has a message. Only then
  the next step or the next tick starts. The order that goldens see is the one of M6.

**Inspector**
- The program answers a request between two of its turns: it settles, commits, and asks the render side, which first applies that
  commit and then answers from it. The answer therefore holds the nodes of exactly the commit whose facts the program has.
- Events that the user made meanwhile are delivered after the answer. A look (`hovered`, `pressed`) can be ahead of its handler; a
  value of the program never is.
- `click`, `pointer` and `key` go to the render side as input; the events they cause come back in the answer and are handled before
  the reply is written. A request made while a handler is busy waits for the handler.
- The revision is counted from the answered trees, as before.

**Special cases**
- *Hot reload:* the thread and the surfaces live on, and motion goes on while the project is checked. The first commit of the new
  generation replaces the trees; an event of an older generation is dropped.
- *An output that goes:* the render side closes its surfaces at once and tells the program, whose `each_output` closes the scopes. Commits
  for a surface that is gone are ignored.
- *A panic in a handler* is reported by the program as before. *A panic of the render thread* is a defect of Kachel: the program
  ends with the exit code of a panic instead of going on without a display.
- *The end:* the program sends `Stop`; the render side closes the surfaces and frees the GPU on its own thread, and the program joins it.

**A moving panel as a texture (M7-05)**
- It is used when the content of a panel moves as a whole: only `translate_x`, `translate_y` and `opacity` of the panel itself
  run, `scale` is 1, and the opacity ends at 0 or 1. Any other motion is drawn as before.
- The content is drawn once at full opacity, at its place on whole device pixels, and the texture is blended with the opacity. A
  half-faded panel therefore no longer shows its background through its texts; at 0 and 1 the picture is the same as before, which is
  why the opacity has to end there.
- A change of the content draws the texture again. It is freed with the first frame after the motion.
- The frame log gets the fields `texture` (`none`, `drawn`, `moved`).

## Consequences
- Folding (`style.rs`), motion state and the frame path of `kachel-ui` are rebuilt around the render tree.
- Program and render tree hold the texts and props of the nodes twice; the memory budget covers this.

## Measurement of the render thread, idle (M7-03, #168)
`examples/bar` with a fake niri on a headless sway with lavapipe, release binaries, jit, three runs each at the same time,
2026-12-22. VmRSS after 5 s and CPU over the 10 s after that. lavapipe adds memory that a real GPU does not, so only the
difference counts; the numbers on niri are still to be measured by the user.

| binary | VmRSS MB | CPU | threads |
|---|---|---|---|
| one thread (#167) | 61.4 to 65.3, mean 62.8 | 0.00 % | 8 |
| render thread (#168) | 62.0 to 65.3, mean 63.2 | 0.00 % | 9 |

While a handler blocks for two seconds, the panel of the sway test draws about 110 frames, the longest gap 18 to 30 ms (debug build).

## Measurement of the divided shell, headless (M7-02, #167)
`scripts/panel-motion.sh BIN headless 8`, release binaries of dae2002 and of #167, in turn with the order swapped, 24 pairs, 2026-12-22,
in a container with 2 cores:

| binary | cpu_us median | cpu_us p95 |
|--------|---------------|------------|
| before (dae2002) | 30.4 | 373.9 |
| divided (#167)   | 31.8 | 263.5 |

- The median is 1.1 us higher (paired; in 22 of 24 pairs). The code of a motion frame does the same as before, and the CPU time of all
  threads of the shell over 20 cycles is unchanged: 246.2 ms before, 245.9 ms after (16 pairs, single runs 231 to 257 ms).
- The p95 is lower because the log now times the render side only: settling and walking the program's tree happen before the frame.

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

## Measurement of the moving texture (M7-05, #170)
2026-12-23, in a container with 2 cores and 4 GB, lavapipe (software Vulkan, draws on the CPU), sway headless with pixman and a
1920x1080 output, release binaries: the render tree of #168 (`kachel-168`) against the moving texture (`kachel-170`), six pairs
each in turn with the order swapped, nothing else running. Headless: `scripts/panel-motion.sh BIN headless 8`, 224 slide frames
per run. Sway: `scripts/panel-motion.sh BIN wayland 10` inside a sway of its own (`.agent-notes/slide-sway.sh`). Idle: three runs
of the sample bar per binary, VmRSS after 5 s. The numbers on niri are still to be measured by the user.

| run | binary | slide cpu_us median (p95) | slide present_us median (p95) | slide wall_us median (p95) | cpu_percent |
|---|---|---|---|---|---|
| headless, 8 cycles | #168 | 31.1 (264.8) | 0.6 (2.0) | 31.2 (266.2) | not measured |
| headless, 8 cycles | #170 | 31.7 (265.1) | 0.6 (1.9) | 31.8 (267.1) | not measured |
| sway, 10 cycles | #168 | 1312.3 (2088.1) | 1091.8 (1592.7) | 8315.1 (13932.2) | 39.2 (37.9 to 41.3) |
| sway, 10 cycles | #170 | 1206.2 (1998.0) | 965.7 (1462.8) | 3382.9 (8643.0) | 20.0 (13.1 to 20.9) |

Each cell is the median over the six runs of the value of each run (for a slide, the median or p95 of its frames). The
brackets of cpu_percent are the lowest and highest run. Slide frames per run: 224 (headless), 254 to 262 (sway).

Idle, three runs per binary: #168 VmRSS 61.9 to 62.1 MB, CPU 0.0 to 0.3 %; #170 VmRSS 62.0 to 62.4 MB, CPU 0.0 to 0.2 %.

Texture counts of the new binary, from the frame log (`panel textures`, all frames of each run): headless, per run `none` 8,
`drawn` 16, `moved` 200; sway, per run `none` 10, `drawn` 20, `moved` 224 to 232. So a slide draws the panel twice (in and out)
and moves it in every frame in between.

What the numbers show:
- On sway the slide costs about half the CPU of the whole shell (20.0 % against 39.2 % over the loop). The frame log time per
  slide frame is 8 % lower (median 1206 against 1312 us); the wall time per frame is lower again, so the presents take less
  time. The saving comes mainly from the presents, which lavapipe draws on the CPU, so the sway numbers are an upper bound
  for the GPU of a real machine and say nothing about niri.
- One of the six runs of #170 on sway was much faster than the others (slide median 537 us, 13.1 %); the other five are
  between 1169 and 1238 us. This run is not explained; the spread of the other binary is 1254 to 1390 us.
- Headless draws no texture, so it shows what the frame does without the GPU: 31.7 against 31.1 us median, about 2 % more. The
  likely cause is the content of a moving panel being painted on every frame to compare it with the layer. The ranges of
  the six runs do not overlap (#168 30.6 to 31.5 us, #170 31.6 to 32.9 us).
- Idle memory and idle CPU are the same within the noise of three runs.
- Nothing above is a decision: the budget of 5 % (the user's decision, above) is for niri, which is still to be measured.
