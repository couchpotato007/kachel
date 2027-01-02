# 0068: Animated bindings

Date: 2026-12-21 · Status: proposed (decided by Claude, for review). Implements #110 (M5-03), the springs and tweens of the
motion work of M5 (#106). Builds on the frame clock and the colour transitions of ADR 0067 and the style
values of ADR 0033.

The package `kachel/motion` is superseded by ADR 0077 (M6); the springs, tweens and Reduce Motion stay.

## Context
A transition (ADR 0067) animates a colour that a style changes. A program also drives geometry and values: the width of a
panel, the opacity, a gap. Those change by program state, and they should glide too, with a spring that keeps its
velocity when the target moves. The design must keep the language minimal: no new keyword, no built-in, and no
animation syntax in the grammar. The effort goes into the UI, not into the language (ADR 0010, the guiding principle).

## Decision

**The package.** `spring` and `tween` live in the package `kachel/motion` (`std` source `kachel/motion/motion.kl`), not in
`kachel/style` and not as built-ins. The style package stays the vocabulary of utilities; the motion package is the one
place that knows the animation parameters.

**The identity functions.** `spring(target: a, m: Spring): a` and `tween(target: a, t: Tween): a` return their target.
`Spring = {duration: Duration, bounce: float}`, `Tween = {duration: Duration, easing: style.Style}`. The presets are
values: `smooth` (500 ms, bounce 0.0), `snappy` (500 ms, bounce 0.15), `bouncy` (500 ms, bounce 0.3). In program code the
calls compute nothing, so a program that is run without the UI shows the target.

**The site rule (E0327).** A call is allowed at two sites only: the whole value of a `Length` prop of a built-in element
(`width`, `height`, and the other length props), and a direct argument of a `kachel/style` utility in the `style` list of
a built-in element. The checker walks the element props and the style lists and marks the allowed calls; every other call
of `spring` or `tween` is E0327. Nested calls (a call inside a call argument), calls in a modifier list (`hover`,
`pressed`), in a `derived` value, in a function, or in a component prop are refused: the UI could not animate a value
that is not the one the element shows. A call in the argument of `shadow_color` is refused too (E0327, #127): no driver
names the shadow (ADR 0070), so `s.transition_shadow` is the way to fade it. The animated type is `Length`, `float` or `Color`;
a call with another type gets E0327 with its type, and E0301 when the argument does not fit the site. The rule is checked per package, and only when
the package imports `kachel/motion`, so a package without motion pays nothing.

**Lowering.** A site with a call lowers to the target value, and the call's record is kept beside it as a prop whose name
starts with `$`: `$spring:NAME` for a prop `NAME`, `$tween:NAME` for a prop, and `$spring:style:K` or `$tween:style:K` for
the argument of the utility at index `K` of the `style` list. The UI reads these props (`motion::drivers`). The scene does
not show them: `node_json` leaves the `$` props out of `props`.

**Where the motion runs.** `Motion::step` runs inside `layout`, after `resolve` (the folded values) and before the reuse
check, so the values it shows are the ones laid out. An animated length therefore changes the layout of the frame, and
the frame is laid out again (`layout: full`), while a colour animation keeps the layout reused (ADR 0067).

**The fields.** The motion state of a node is a list of animated fields (`Field`): the colours (`background`, `color`,
`border_color`), `opacity`, the padding and margin sides, `gap`, the sizes and their minimum and maximum, the border sides,
`radius` and `text_size`. A field without a value (an optional size that is not set) is never animated: it jumps.

**Drivers win over transitions.** A field with a driver (a spring or a tween of a site that writes it) runs that driver,
and a transition does not run on it. A style utility argument names the fields it writes (`style::field_names`, the same
bits as the fold), so `s.min_w_px(motion.spring(...))` drives `min_width`. A driver that disappears from the prop, or
that changes kind without a target change, makes the field jump.

**Springs.** An analytic damped oscillator of mass 1: `w0 = 2π / duration`, `zeta = 1 - bounce`. With `x0` the shown
position minus the target and `v0` the shown velocity: for `zeta < 1`, `wd = w0·sqrt(1 - zeta²)` and
`x(t) = e^(-zeta·w0·t)·(x0·cos(wd·t) + ((v0 + zeta·w0·x0)/wd)·sin(wd·t))`; for `zeta = 1`,
`x(t) = (x0 + (v0 + w0·x0)·t)·e^(-w0·t)`. The velocity is the derivative, and a unit test checks it against a finite
difference. A changed target starts a new run from the current position and velocity, so a retarget is continuous in
position and velocity. A spring is settled when every channel is below 0.01 px (0.0005 for a colour channel) and slower
than 0.1 px/s (0.005 per second for a colour channel), or after ten durations; the target is then shown exactly and the
run ends. `bounce` is clamped to `0.0..=0.99`, so `zeta` is never 0.

**Colours.** A colour springs per channel in premultiplied OKLab: `L·α`, `a·α`, `b·α` and `α`, the same space as the
transitions (ADR 0067), then back to sRGB. A colour spring ends on the target colour exactly.

**Tweens.** A tween is a transition with the driver's duration and easing: from the value shown at the change, linear in
the eased fraction for lengths, and mixed in OKLab for colours.

**Scene.** A running animation is listed in the node's `animations` with `kind` `"transition"`, `"spring"` or `"tween"`,
`from` and `to` (`#rrggbbaa` for a colour, `"12.5px"` for a length, a plain number for the opacity) and `progress`, the
elapsed fraction of the duration, rounded to 3 decimals and capped at 1 for a spring.

## Consequences
- The language gains no keyword and no built-in; the site rule is one checker pass and one set of diagnostics (E0327).
- A program that writes `motion.spring` outside a site fails at check time, with a message that says where a call may
  stand.
- Every animated length re-lays out each frame. A panel that animates its width pays for taffy on those frames only; the
  paint-only frames of a colour animation are unchanged.
- The spring is analytic, so a frame costs the same at any time and a retarget needs no solver state beyond the run.
- The thresholds and the presets are fixed in the UI and the package, not per program; a program that needs another feel
  writes its own `Spring` record.

## Alternatives considered
- A `spring` keyword: rejected, the language stays minimal and the animation lives in a package (the guiding principle).
- A call at any value, animated by the UI wherever it lands: rejected, the UI could not tell which field the value drives.
- A numerical integrator for the spring: rejected, the analytic form gives exact settling and continuity on a retarget.
- Springs on the transitions' colour group only: rejected, the width of a panel is the main use.

## Amendment (2026-12-21, #124): Reduce Motion

Status: proposed (decided by Claude, for review). Implements #124 (M5-17), part of #106.

`KACHEL_REDUCED_MOTION=1` turns Reduce Motion on; any other value, or none, is off. A shell reads it once when it starts (`run`,
and each generation of a hot reload), and a `render` reads it once when it starts. The mode is given to the motion of each
surface, so no frame reads the environment.

Under Reduce Motion:
1. The colours and the opacity animate as they do without it: transitions, springs and tweens run for their full duration.
2. Every other animated field (translate and scale, sizes, padding, margin, gap, border widths, radius, text size, and the
   shadow) jumps to its target. No transition, spring or tween runs on it; a driver's target is shown at once. The shadow
   jumps too: its spec is layers of geometry, not a colour.
3. A node whose `starting` or `exiting` style changes a field of rule 2 fades its opacity instead of moving: 150 ms of
   `ease_out`, from 0 to its opacity when it enters, from its opacity to 0 when it leaves. The ghost of a leaving node is
   removed when the fade ends. When the `starting` or `exiting` style sets the opacity itself, that opacity runs as written
   and no fade is added.

The scene of a surface (`kachel inspect --json tree`, `kachel render --json`, and the `out.json` of a render) has
`"reduced_motion": true` at its top level when the mode is on. The key is absent when it is off, so the scenes of the other
runs do not change.

Why: large movements, such as a slide or a spring of a width, are what vestibular discomfort reacts to; a fade of the
opacity and a colour change are not. The environment variable is a switch that a headless run and a golden can set. A
desktop setting (a portal) is not read yet.
