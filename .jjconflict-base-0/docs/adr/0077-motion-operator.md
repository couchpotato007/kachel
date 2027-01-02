# 0077: Motion is written at the value, with `~`

Date: 2026-12-22 · Status: accepted (decided by the user in the M6 grilling session). Supersedes the syntax of ADR 0067
(transition utilities) and ADR 0068 (`kachel/motion`); amends ADR 0069. The frame clock, the OKLab mixing, the analytic
springs and Reduce Motion of these ADRs stay. To be implemented in M6. The points under "Details" are proposed (decided by
Claude, for review).

## Context
Motion has three mechanisms today: transition groups in the style list, `motion.spring` and `motion.tween` around a value, and
the lifecycle modifiers, which need a transition beside them. What moves and how is written in different places.

## Decision
1. **One operator.** `value ~ motion` says that the shown value glides to each new `value`:
   `width = if open then 200px else 40px end ~ Bouncy`. It replaces the transition, duration, easing and delay utilities and the
   package `kachel/motion`.
2. **It is allowed only where the UI shows a value:** as the whole value of a property or of an entry of a modifier block, and as
   an argument of a paint written directly in a `paint` list. Anywhere else it is a compile error (`E0327`).
3. **The base motion covers the modifiers.** The motion of a property also carries its changes through `hover`, `pressed`,
   `starting` and `exiting`. A `~` in the modifier block overrides it while that modifier is entered.
4. **Paint stacks glide paint by paint** when both stacks have the same kinds of paint in the same order; otherwise the old
   stack cross-fades into the new one.

## Details (proposed)
- **`Motion`** is a prelude enum: the springs `Smooth`, `Snappy`, `Bouncy` and `Spring({duration, bounce})`, the curves
  `Ease(Duration)`, `EaseIn(Duration)`, `EaseOut(Duration)`, `EaseInOut(Duration)` and `Linear(Duration)`, and
  `Delay(Duration, Motion)`. The presets and curves keep the numbers of ADR 0067 and ADR 0068.
- **Precedence.** `~` binds loosest of all operators, below `|>`, and does not chain.
- `~` parses in every expression, left-associative; the checker allows one `~` at a property of an element (E0327 elsewhere
  or chained); a property that does not glide is E0335. It lowers to the value and a `$motion:NAME` prop (M6-06).
- **Types.** The left side is a `Length`, `float`, `Color` or `[Paint]`.
- **A motion on a paint's argument** wins over the motion of the whole stack for that argument.
- **`starting` and `exiting` without any motion** use `Ease(150ms)`, because without a glide they would show nothing. A changed
  value without a motion jumps everywhere else.
- The first value never animates; a changed target keeps the shown value, and a spring its velocity (ADR 0068).
- A `Delay` holds the shown value, then runs its motion; delays add up. `padding ~ m` drives the four sides (M6-06).
- A `paint` entry of `starting` or `exiting` runs the stack like any change of it (glide or cross-fade), with the block's motion,
  else the `paint` motion, else `Ease(150ms)` (M6-08).
- A `~` inside `hover` or `pressed` drives its property while the block holds; leaving the block runs the base motion (M6-07).
- A stack with the same kinds in the same order glides layer by layer; any other change cross-fades from the shown layers;
  an interruption starts from what is shown (M6-07).
- The arguments that glide are `Fill`'s color and a border's width and color; their motion wins in a glide, a cross-fade uses
  the stack's (M6-07c).
- A lifecycle field glides with the block's `~`, else the property's own motion, else `Ease(150ms)`; a node that returns while
  its ghost runs glides from what the ghost shows with the `starting` motion (M6-08). The same holds for a popup or a panel, also when a
  component builds it: its ghost is in the tree of its parent, so its surface takes over the runs of the ghost (#197).
- Reduce Motion: colours and opacity run, geometry jumps, and a lifecycle change of geometry fades the opacity over 150 ms
  (ADR 0068); a paint stack's run is always a cross-fade over its driver's duration (M6-07).

## Alternatives
- A block `animate = { width = bouncy }` beside the properties, as in Slint: two places to read for one value.
- The calls `spring(...)` and `tween(...)` around the value: they look like functions but work only at some sites.

## Consequences
- The grammar gains one operator, the first change of the language core for the UI since `key`.
- `animations` in the scene JSON name paint arguments by path, such as `paint[0].color`.
