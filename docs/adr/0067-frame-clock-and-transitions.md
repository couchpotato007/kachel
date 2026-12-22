# 0067: Frame clock and colour transitions

Date: 2026-12-21 · Status: proposed (decided by Claude, for review). Implements M5-01 (#108), the tracer bullet of the
motion work of M5 (#106). Builds on the paint-only frames of ADR 0064 and the style values of ADR 0062.

The transition utilities are superseded by ADR 0077 (M6); the frame clock and the colour mixing stay.

## Context
A shell changes its look when the pointer or the program changes a value, and until now the change was a jump. M5 asks
for transitions: a colour moves to its new value over a time, and a frame is drawn only while something moves. Headless
runs (`kachel render`, the inspector, the golden tests) must be deterministic, so the frame clock has to run on the fake
clock of the run (ADR 0031).

## Decision
1. **Transition utilities.** The variant `Transition(int)` holds a bit set of groups; bit 1 is the colours
   (`s.transition_colors`). Bits 2 (opacity), 4 (shadow), 8 (transform) and 16 (layout) are reserved. `s.duration(d)` and
   `s.duration_75` to `s.duration_1000` give the duration in ms (a negative one is 0ms). `s.ease_linear`, `s.ease_in`,
   `s.ease_out`, `s.ease_in_out` give the curve (variant `Ease(int)`). Groups and curves have only named constants, no
   function taking the number, so no bit set or curve number reaches program code. Defaults: 150ms and the default
   curve, `cubic-bezier(0.4, 0, 0.2, 1)` (Tailwind v4). A transition is not inherited.
2. **Paint only.** `Computed::transition` is a paint field: `layout_eq` ignores it, so a transition reuses the layout
   (ADR 0064). Its scene entry is `"transition"` in `computed`, and it is written only when a group is set.
3. **Colour space.** Colours are interpolated in OKLab (Björn Ottosson's matrices, sRGB transfer functions), premultiplied
   by alpha, so a transparent colour keeps the hue of the other one. The curve is a cubic bezier solved on x(u) = t by
   Newton with a bisection fallback.
4. **Path keys.** A transition is keyed by the node path of `mark` (`0`, `0/2`). A path first seen takes its value and
   animates nothing. M5-05 changes `for` items to keys, so that a moved item keeps its transitions.
5. **Interruption.** A target that changes during a transition starts a new one from the colour shown at that time, with
   the full duration. An inherited `color` takes the parent's shown colour and runs no transition of its own. A
   `border_color` that is not written follows the text colour.
6. **Frame clock.** `Runtime::request_frame(FRAME_MS, cb)` is a debounced timer with `FRAME_MS = 16` (a frame every 16 ms
   of fake time while something animates). A surface is drawn again on such a tick only while its transition runs; an
   idle shell requests no frame.
7. **Scene.** A node whose transitions run has `"animations": [{"property", "from", "to", "progress", "kind"}]` (colours as
   `#rrggbbaa`, progress a linear fraction rounded to 3 decimals). The key is omitted when no transition runs.
8. **Stepping in the inspector.** `time.advance ms=N` moves the clock by frames: each timer due on the way runs, then the
   tree is settled and drawn, so a change inside the span starts its transition at its own time. A frame is drawn at the
   target. `time.advance settle=true` steps frames of `FRAME_MS` while a transition runs.
9. **Render flags.** `kachel render --at DURATION` (`150ms`, `2s`) renders the frame at that fake time, with the frames of
   the timers due on the way. `--settle` runs the transitions from `--at` (or from time 0) until they end. `--advance MS`
   stays and means `--at MSms`. A bad duration is E0010.
10. **E0032.** Settling stops with E0032 (the animations did not settle within 60 s) when a transition keeps running for
    60 s of fake time, as when a value changes every 100 ms under a 200 ms transition.
11. **Golden steps on both backends.** A case with `steps` runs its shell on the interpreter too (ADR 0040 pattern), and
    its transcript, stderr and artifacts must match the expected files.

## Consequences
- Animations cost frames only while they run; the idle shell is unchanged (the `shell_surfaces` idle test).
- Colour is the only animated group. Opacity, shadow, transform and layout follow with M5-04 and M5-06 in the reserved bits.
- A tree that changes its shape at a path animates against the node that held the path before; M5-05 fixes this with keys.
- The interval of 16 ms is the headless choice. On Wayland the frame clock is the frame callbacks of each surface, see the
  ADR 0032 amendment of 2026-12-21.
