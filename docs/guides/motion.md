# Motion

Transitions animate a change of a computed colour over time, on one frame clock that ticks only while something moves.

## Transitions

A transition starts when a computed value of an element changes, through a `hover` or `pressed` modifier or through
program state, and the element's style lists a transition group:

```kachel check
import "kachel/style" as s

component Fade()
  Button { text = "fade", style = [s.p(2), s.transition_colors, s.duration_200, s.ease_out, s.bg(s.slate_700), s.hover([s.bg(s.sky_500)])] }
end
```

- `s.transition_colors` animates the background, text and border colours. Without more utilities a transition takes
  150ms on the default curve, `cubic-bezier(0.4, 0, 0.2, 1)` (Tailwind v4).
- `s.duration_75`, `_100`, `_150`, `_200`, `_300`, `_500`, `_700`, `_1000`, or `s.duration(250ms)`, set the duration.
- `s.ease_linear`, `s.ease_in`, `s.ease_out`, `s.ease_in_out` set the curve.
- Colours mix in OKLab, premultiplied by alpha, so a fade does not pass through grey, and a fade from transparent keeps
  the hue.
- The first value of an element never animates. A change during a transition starts a new one from the colour shown at
  that moment, with the full duration.
- An inherited text colour follows the parent's shown colour.
- A colour, opacity or transform transition changes paint only: the layout of the last frame is reused
  (`layout: reused`).

### Groups

A transition utility is a group of values; the groups are a bit set, and the later transition utility of a list wins, as
in Tailwind (`transition_colors` then `transition_opacity` is the opacity alone). Names follow Tailwind v4.

| Utility | Covers | Layout |
| --- | --- | --- |
| `s.transition_colors` | background, text and border colours | reused |
| `s.transition_opacity` | opacity | reused |
| `s.transition_transform` | `translate_x`, `translate_y`, `scale` | reused |
| `s.transition` | colours, opacity and the shadow | reused |
| `s.transition_shadow` | the box shadow (its layers, `shadow` group) | reused |
| `s.transition_all` | all of the above, and every length: padding, margin, gap, sizes, border widths, radius, text size | full on every frame |
| `s.transition_none` | nothing: a change jumps | |

`s.transition` does not include the transform: a transform is animated by `transition_transform` or `transition_all`
(decided in #106). The shadow is in the `shadow` group, so `transition` and `transition_all` cover it.

`s.transition_shadow` animates a box shadow (#113, ADR 0070). The layers interpolate numerically (offset, blur and spread),
their colours in OKLab; a layer that one side lacks fades in from transparent with the geometry of the other side. A
change of a gradient stop (`s.from`, `s.via`, `s.to`) is a colour change and fades on the colour group; a change of the
gradient direction jumps.

```kachel check
import "kachel/style" as s

component Lift()
  Button { text = "lift", style = [s.p(2), s.bg(s.slate_700), s.transition_shadow, s.duration_200, s.hover([s.shadow_lg])] }
end
```

`transition_all` forces a full layout on each frame of the transition, because the lengths change;
use it for what needs one.

```kachel check
import "kachel/style" as s

component Card()
  Button { text = "card", style = [s.p(2), s.transition_all, s.duration_300, s.hover([s.p(4), s.translate_y(-1)])] }
end
```

`s.delay_75`, `_100`, `_150`, `_200`, `_300`, `_500`, `_700`, `_1000`, or `s.delay(100ms)`, wait before the transition starts
(a negative delay is 0). Until the delay has passed the element shows the value it had, and the run is listed in
`animations` with `progress` 0. A change during the delay starts the new transition from the value shown, with its own
delay.

## Animated bindings

`kachel/motion` animates a value that the program drives (ADR 0068): `motion.spring(target, m)` and
`motion.tween(target, t)` take the value the program wants, and the UI glides the shown value to it. In program code a
call is the identity, so its value is its target.

```kachel check
import "kachel/motion"
import "kachel/style" as s

component Bar()
  state open = false
  Row { style = [s.p(1)],
    Box { width = motion.spring(if open then 200px else 40px end, motion.bouncy), height = 20px,
      style = [s.bg(motion.tween(if open then s.sky_500 else s.slate_700 end, {duration = 200ms, easing = s.ease_out}))] },
  }
end
```

- A call is allowed in two sites only: the whole value of a `width` or `height` prop (or another `Length` prop) of a
  built-in element (`Text`, `Row`, `Column`, `Box`, `Button`, `Popup`, `Panel`), and a direct argument of a `kachel/style`
  utility in the `style` list of such an element. Anywhere else it is E0327. A nested call, a call in a modifier list, or a call
  on a `derived` value is refused by the same rule, and so is a target that is not a `Length`, a `float` or a `Color`.
  The shadow is not animated by a call: a `spring` or `tween` in `s.shadow_color` is E0327 (ADR 0070), so write
  `s.transition_shadow` and a duration in the list instead.

```kachel error=E0327
import "kachel/motion"
component Bar()
  let x = 10px
  derived w = motion.spring(x, motion.smooth)
  Box { width = w }
end
```

- `motion.smooth` settles without overshoot (500 ms, bounce 0.0), `motion.snappy` overshoots a little (500 ms, bounce
  0.15), `motion.bouncy` overshoots visibly (500 ms, bounce 0.3). Write `{duration = 300ms, bounce = 0.1}` for another
  spring, and `{duration = 300ms, easing = s.ease_in}` for a tween.
- A spring is an analytic damped oscillator of mass 1 with the period `duration`. `bounce` 0 is critically damped, so
  it never overshoots. It is settled when every channel is within 0.01 px (0.0005 for a colour) of the target and slower
  than 0.1 px/s, or after ten durations; the target is then shown exactly.
- A colour springs in premultiplied OKLab, channel by channel, so it does not pass through grey.
- The first value of a prop or an argument never animates. A changed target keeps the position and the velocity of a
  spring; a tween restarts from the value shown, as a transition does.
- A field driven by a spring or tween is not animated by a transition too: the driver wins.
- An animated length re-lays out the element on every frame (`layout: full`), since its size changes.
- The scene lists a running animation in `animations` with `kind` `"spring"` or `"tween"`, and `from` and `to` as
  `#rrggbbaa` or `"12.5px"`.

## Enter and exit

`s.starting([...])` and `s.exiting([...])` (ADR 0069) make an element glide in when an `if` or a `for` builds it, and out
when it is removed. The values are those of the element's transition: a value the transition covers glides, and a value it
does not cover jumps.

```kachel check
import "kachel/style" as s

component Toast({open = true})
  Column {
    if open then
      Box { style = [s.p(2), s.bg(s.slate_700), s.transition_all, s.duration_200, s.starting([s.opacity(0), s.translate_y(-2)]), s.exiting([s.opacity(0)])] },
    end,
  }
end
```

```kachel check
import "kachel/style" as s

component Items({rows = [1, 2, 3]})
  Column {
    for n in rows key n do
      Text { text = "item {n}", style = [s.transition_all, s.duration_200, s.starting([s.opacity(0)]), s.exiting([s.opacity(0)])] },
    end,
  }
end
```

- `starting` gives the values the element glides FROM when it appears; it is folded only in the first frame of the node.
  Its values are not in the style of a normal frame, so a `starting` that is not covered by a transition shows nothing.
- `exiting` gives the values it glides TO while it leaves. The element stays in the layout for the glide (`exiting: true`
  in the scene, `kind` `exiting` in `animations`), takes no pointer input, and is removed when the glide is done. Only the
  removed element animates: its children are frozen as they were shown.
- A node keeps its identity across frames: its place among its parent's entries, and for a `for` item its `key`. Reordering
  a keyed `for` runs no glide for the items that stayed; an `if` that toggles a sibling does not change the identity of
  the other nodes.
- An element that returns while its exit glide runs starts from the values its ghost shows, on its own transition (kind
  `transition`), not from `starting`.
- `starting` also applies on the first frame of a surface: a bar or a panel whose root child has `starting` animates in when
  it opens.

## Reduce Motion (#124)

`KACHEL_REDUCED_MOTION=1` turns Reduce Motion on for `kachel run` and `kachel render`. Any other value, or none, is off. The
variable is read once when the shell (or the render) starts. ADR 0068 (its amendment of 2026-12-21) has the rules:

- Colours and opacity animate as they do without it: a colour transition runs its full duration.
- Every other field (translate, scale, sizes, padding, margin, gap, borders, radius, text size, shadow) jumps to its target
  at once. A spring or a tween on such a field shows its target at once and runs nothing.
- An element that enters or leaves with `starting` or `exiting` does not move. It fades its opacity over 150 ms (`ease_out`)
  instead, unless its `starting` or `exiting` style sets the opacity itself: then that opacity runs as written.

The scene of a surface has `"reduced_motion": true` at its top level (`kachel inspect --json tree`, `kachel render --json`);
the key is absent when Reduce Motion is off. To try it on the sample bar on niri, run
`KACHEL_REDUCED_MOTION=1 kachel run examples/bar`: the date no longer slides in, it fades, and the colours still fade.

To test it headless, give a golden case an `env` file with `KACHEL_REDUCED_MOTION=1`. `tests/golden/inspect/reduced_motion_on`
runs the same shell as `reduced_motion_off` and differs from it only by that file.

## The frame clock

There is one clock per shell. Headless it is the fake clock of the run, with a frame every 16 ms while a transition
runs. An idle shell requests no frame and draws nothing. On Wayland each surface draws on its frame callbacks while it
animates, at its output's refresh rate; an idle surface requests none.

The scene JSON (`kachel inspect --json tree`) lists what is moving on each node:
`"animations": [{"property": "background", "from": "#334155ff", "to": "#0ea5e9ff", "progress": 0.5, "kind":
"transition"}]`. `progress` is the linear fraction of the duration. The key is left out when nothing on the node moves.
`computed` shows the colour shown at that time and the node's `transition` (groups, duration, easing).

## Stepping through an animation

- `kachel inspect clock.advance by=100` moves a held fake clock by frames: each timer due on the way runs, so a change
  inside the span starts its transition at its own time.
- `kachel inspect clock.advance settle=true` steps frames until nothing moves. After 60 s of fake time it gives E0032.
- `kachel inspect wait` answers `{"waited": ms}` once nothing moves (on a real clock too, where the reply is parked until then),
  and E0035 if the shell is still busy after its timeout (`kachel explain E0035`).
- In golden `steps` files, `advance 100ms` and `settle` are short for these two.
- `kachel render ... --at 150ms` renders the frame at that fake time. `--settle` runs on until the transitions end.
  `--advance MS` means `--at MSms`.
