# Motion

Values that glide: `value ~ motion` at a property, on one frame clock that ticks only while something moves.

## The operator `~`

`value ~ motion` says that the shown value glides to each new `value` (ADR 0077). It does not matter why the value changes:
program state, a source, or a `hover` or `pressed` block.

```kachel check
component Bar()
  state open = false
  Row {
    padding = 4px, on_click = fn() open = not open end,
    Box {
      width = if open then 200px else 40px end ~ Bouncy, height = 20px,
      paint = [Fill(if open then #0ea5e9 else #334155 end)] ~ Ease(200ms),
      hover = { paint = [Fill(#38bdf8)] },
    },
  }
end
```

- `~` stands behind the whole value of a property of a built-in element, of an entry of a modifier block, or of an argument
  of a paint written directly in a `paint` list. Anywhere else it is `E0327`. It binds loosest of all operators, so an `if`
  or a pipe needs no parentheses, and it does not chain.
- A `Length`, a `float`, a `Color` and a paint stack glide; any other property with a `~` is `E0335`.
- On an argument of a `Shader`, WGSL or Kachel, `~` glides a `float`, a `Length` or a `Color`; a vector argument is
  `E0327` (ADR 0083).
- The first value never animates. A value without a `~` jumps.
- A color, an opacity, a transform and a paint change paint only: the layout of the last frame is reused
  (`layout: reused`). A length (`width`, `padding`, `gap`, `size`, the `x` and `y` of a placed child, ...) lays out again
  on every frame of its glide.
- `padding ~ m` and `margin ~ m` drive the four sides.
- An inherited text color follows the color its ancestor shows.

```kachel error=E0327
component Bar()
  let w = 10px ~ Smooth
  Box { width = w }
end
```

## Motions

`Motion` is a prelude enum.

| Motion | What it does |
| --- | --- |
| `Smooth`, `Snappy`, `Bouncy` | a spring of 500 ms with bounce 0.0, 0.15 or 0.3 |
| `Spring({duration, bounce})` | a spring of its own |
| `Ease(d)` | the curve `cubic-bezier(0.4, 0, 0.2, 1)` over the duration `d` |
| `EaseIn(d)`, `EaseOut(d)`, `EaseInOut(d)`, `Linear(d)` | the other curves |
| `Delay(d, motion)` | holds the shown value for `d`, then runs `motion`; nested delays add up |

With a duration of 0 ms or less the value jumps to its target.

- A spring is an analytic damped oscillator of mass 1 with the period `duration`. Bounce 0 is critically damped, so it never
  overshoots. It is settled when every channel is within 0.01 px (0.0005 for a color) of the target and slower than 0.1
  px/s, or after ten durations; the target is then shown exactly.
- A change during a glide starts from the value shown at that moment: a spring keeps its velocity, a curve starts again with
  its full duration, a delay waits again.
- Colors mix in OKLab, premultiplied by alpha, so a fade does not pass through grey, and a fade from transparent keeps the
  hue.

```kachel check
component Dots({on = true})
  Row {
    gap = 4px,
    Box { width = 8px, height = 8px, opacity = if on then 1.0 else 0.2 end ~ Linear(200ms) },
    Box { width = 8px, height = 8px, opacity = if on then 1.0 else 0.2 end ~ Delay(100ms, EaseInOut(200ms)) },
    Box { width = if on then 16px else 8px end ~ Spring({duration = 300ms, bounce = 0.1}), height = 8px },
  }
end
```

## Hover and pressed

The motion of a property also carries its changes through `hover` and `pressed`. A `~` inside a block replaces it on the way
in, while that block holds; the way out runs the motion of the property.

```kachel check
component Lift()
  Box {
    padding = 8px, translate_y = 0px ~ Ease(300ms), color = #cbd5e1 ~ Ease(150ms),
    hover = { translate_y = -4px ~ Bouncy, color = #ffffff },
    pressed = { translate_y = 0px },
    Text { text = "lift" },
  }
end
```

## Paint stacks

- `paint = [...] ~ motion` moves the whole stack. When the old and the new stack have the same kinds of paint in the same
  order, it glides layer by layer; any other change cross-fades from what is shown. To let a shadow fade in, keep it in both
  stacks and make its color transparent in one.
- The color of a `Fill` and the width and color of a border may have a `~` of their own. In a glide it wins over the motion
  of the stack.

```kachel check
component Tab({active = false})
  Box {
    padding = 6px,
    paint = [
      Shadow({y = 2px, blur = 4px, color = if active then #00000040 else #00000000 end}),
      Fill(if active then #1e52b7 else #334155 end ~ Ease(300ms)),
      BorderBottom(if active then 3px else 1px end ~ Bouncy, #38bdf8),
    ] ~ Ease(150ms),
    Text { text = "tab" },
  }
end
```

## Enter and exit

The blocks `starting` and `exiting` (ADR 0069) make an element glide in when an `if` or a `for` builds it, and out when it is
removed.

```kachel check
component Toast({open = true})
  Column {
    if open then
      Box {
        padding = 8px, paint = [Fill(#334155)], opacity = 1.0 ~ Ease(200ms),
        starting = { opacity = 0.0, translate_y = -8px ~ Smooth },
        exiting = { opacity = 0.0 },
        Text { text = "saved" },
      },
    end,
  }
end
```

```kachel check
component Items({rows = [1, 2, 3]})
  Column {
    for n in rows key n do
      Text { text = "item {n}", starting = { opacity = 0.0 }, exiting = { opacity = 0.0 } },
    end,
  }
end
```

- `starting` gives the values the element glides from when it appears, `exiting` the values it glides to while it leaves.
  Each value runs with the `~` in the block, else with the motion of the property, else with `Ease(150ms)`.
- A leaving element stays in the layout for its glide (`exiting: true` in the scene, `kind` `exiting` in `animations`), takes
  no pointer input, and is removed when the glide is done. Only the removed element animates: its children are frozen as
  they were shown.
- A node keeps its identity across frames: its place among its parent's entries, and for a `for` item its `key`. Reordering
  a keyed `for` runs no glide for the items that stayed; an `if` that toggles a sibling does not change the identity of the
  other nodes.
- An element that returns while its exit glide runs starts from the values its ghost shows, with the motions of `starting`.
- `starting` also applies on the first frame of a surface: a bar or a panel whose root has `starting` animates in when it
  opens.
- A `starting` glide waits for the element's own picture. While the `paint` of the element holds a picture that is
  `loading`, the element shows its `starting` values and the scene marks it `waits_for_picture` (ADR 0091). The glide
  begins when the picture is `ready` or `failed`, so a photo fades in however long it takes to load. Only the first
  frame of an element waits: a picture that changes later starts no glide. A photo that fades in:

```kachel check
component Photo({path})
  Box {
    width = 200px, height = 120px, paint = [Image(path, {fit = Cover})],
    opacity = 1.0 ~ Ease(400ms), starting = { opacity = 0.0 },
  }
end
```

## Reduce Motion (#124)

`KACHEL_REDUCED_MOTION=1` turns Reduce Motion on for `kachel run` and `kachel render`. Any other value, or none, is off. The
variable is read once when the shell (or the render) starts. ADR 0068 (its amendment of 2026-12-21) and ADR 0077 have the
rules:

- Colors and opacity animate as they do without it: a color runs its full duration.
- Every other property (transforms, sizes, padding, margin, gap, radius, text size) jumps to its target at once.
- A paint stack always cross-fades, over the duration of its motion. A stack of shader paints is the exception: its floats
  and colours glide, its lengths jump (ADR 0079, #172).
- An effect glides its floats and colours with `~` as a shader paint does, and its `margin` jumps (ADR 0079, #174).
- An element that enters or leaves with `starting` or `exiting` does not move. It fades its opacity over 150 ms (`ease_out`)
  instead, unless the block sets the opacity itself: then that opacity runs as written.

The scene of a surface has `"reduced_motion": true` at its top level (`kachel inspect --json tree`, `kachel render --json`);
the key is absent when Reduce Motion is off. To try it on the sample bar on niri, run
`KACHEL_REDUCED_MOTION=1 kachel run examples/bar`: the calendar no longer slides in, it fades, and the colours still fade.

To test it headless, give a golden case an `env` file with `KACHEL_REDUCED_MOTION=1`. `tests/golden/inspect/reduced_motion`
is such a case; the same motions without that file are checked in `tests/golden/inspect/motion_props` and `lifecycle`.

## The frame clock

There is one clock per shell. Headless it is the fake clock of the run, with a frame every 16 ms while a value
glides. An idle shell requests no frame and draws nothing. On Wayland each surface draws on its frame callbacks while it
animates, at its output's refresh rate; an idle surface requests none.

The scene JSON (`kachel inspect --json tree`) lists what is moving on each node:
`"animations": [{"property": "translate_y", "from": "-8px", "to": "0px", "progress": 0.5, "kind": "tween"}]`. `kind` is
`tween` (a curve), `spring`, `starting` or `exiting`; `progress` is the linear fraction of the duration. An argument of a paint
has a path such as `paint[0].color`. The key is left out when nothing on the node moves. `computed` shows the values at that
time. While a paint stack moves, `paint_shown` has its layers at that time and `paint_run` its `mode` (`glide` or `fade`),
`progress` and `kind`; this covers a shadow and a gradient too, which have no entry of their own.

## Stepping through an animation

- `kachel inspect clock.advance by=100` moves a held fake clock by frames: each timer due on the way runs, so a change
  inside the span starts its glide at its own time.
- `kachel inspect clock.advance settle=true` steps frames until nothing moves. After 60 s of fake time it gives E0032.
- `kachel inspect wait` answers `{"waited": ms}` once nothing moves (on a real clock too, where the reply is parked until then),
  and E0035 if the shell is still busy after its timeout (`kachel explain E0035`).
- In golden `steps` files, `advance 100ms` and `settle` are short for these two.
- `kachel render ... --at 150ms` renders the frame at that fake time. `--settle` runs on until nothing moves.
  `--advance MS` means `--at MSms`.
