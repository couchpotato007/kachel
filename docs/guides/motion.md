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
- A colour transition changes paint only: the layout of the last frame is reused (`layout: reused`).

## The frame clock

There is one clock per shell. Headless it is the fake clock of the run, with a frame every 16 ms while a transition
runs. An idle shell requests no frame and draws nothing. On Wayland each surface draws on its frame callbacks while it
animates, at its output's refresh rate; an idle surface requests none.

The scene JSON (`kachel inspect --json tree`) lists what is moving on each node:
`"animations": [{"property": "background", "from": "#334155ff", "to": "#0ea5e9ff", "progress": 0.5, "kind":
"transition"}]`. `progress` is the linear fraction of the duration. The key is left out when nothing on the node moves.
`computed` shows the colour shown at that time and the node's `transition` (groups, duration, easing).

## Stepping through an animation

- `kachel inspect time.advance ms=100` moves a held fake clock by frames: each timer due on the way runs, so a change
  inside the span starts its transition at its own time.
- `kachel inspect time.advance settle=true` steps frames until nothing moves. After 60 s of fake time it gives E0032.
- In golden `steps` files, `advance 100ms` and `settle` are short for these two.
- `kachel render ... --at 150ms` renders the frame at that fake time. `--settle` runs on until the transitions end.
  `--advance MS` means `--at MSms`.
