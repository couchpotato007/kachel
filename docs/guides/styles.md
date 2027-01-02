# Styles

The look of an element: named properties for layout and text, and a stack of paints for its box.

Every property is written at most once, in any order (ADR 0076). A property is a binding like any other: it is evaluated
again when what it reads changes. An element with no properties has no padding and no paint. How a value glides to a new one
(`~`) is in `kachel doc guide motion`.

## Spacing and size

- `padding` and `margin` are lengths, each also as `_x`, `_y`, `_top`, `_right`, `_bottom` and `_left`. The more specific one
  wins, whatever the order: a side over an axis, an axis over all. `gap` is the space between the children of a `Row`,
  `Column` or `Box`.
- A negative padding or gap is `E0329`; a margin may be negative.
- `width` and `height` set the size, else the content does (a root fills its surface). `min_width`, `min_height`, `max_width`
  and `max_height` limit it.

```kachel check
component Card()
  Column {
    padding = 12px, padding_top = 8px, gap = 4px, min_width = 160px, max_width = 320px,
    Text { text = "title", margin_bottom = 4px },
    Text { text = "body", padding_x = 2px },
  }
end
```

```kachel check
component Sides()
  Row {
    justify = Between, min_height = 24px, max_height = 48px, padding_right = 8px, padding_bottom = 2px, padding_left = 12px,
    Box { width = 20px, height = 20px, margin_top = 2px, margin_right = 6px },
    Box { width = 20px, height = 20px, margin_x = 4px, margin_y = 1px },
    Box { width = 20px, height = 20px, margin_left = -4px },
  }
end
```

## Rows, columns and boxes

- `justify` places the children on the main axis (`Start`, the default, `Center`, `End`, `Between`), `align` on the cross
  axis (`Start`, `Center`, `End`, `Stretch`). A `Row` starts with `align = Center`, a `Column` and a `Box` with `Start`.
- `align_self` on one child replaces its container's `align` for it.
- `grow` and `shrink` (`int`) are the flex factors of a child: a `Box { grow = 1 }` is a spacer.
- `wrap = true` continues on the next line when the children do not fit; `gap` applies between the lines too.

```kachel check
component Tags()
  Row {
    wrap = true, gap = 4px, width = 120px, align = Start,
    Box { width = 40px, height = 40px, align_self = End, paint = [Fill(#ef4444)] },
    Box { width = 40px, align_self = Stretch, paint = [Fill(#3b82f6)] },
    Box { grow = 1, shrink = 0 },
    Text { text = "last" },
  }
end
```

A child of a `Box` can leave the flow: `place` puts it at one of the nine places of the box (`TopLeft`, `TopCenter`,
`TopRight`, `MiddleLeft`, `Middle`, `MiddleRight`, `BottomLeft`, `BottomCenter`, `BottomRight`), and `x` and `y` move it right
and down from there. `x` or `y` alone mean `TopLeft`. In a `Row` or `Column` they are `E0330`.

```kachel check
component Badge({count = 3})
  Box {
    width = 32px, height = 32px, radius = 6px, paint = [Fill(#334155)],
    Text { text = "{count}", place = TopRight, x = 4px, y = -4px, size = 10px, padding_x = 3px, radius = 6px, paint = [Fill(#ef4444)] },
  }
end
```

## Text values

`color`, `size` (a length), `weight` (1 to 1000, bold from 600) and `font` (a family name, see "Fonts") are allowed on every
element and pass on to its children until one sets its own. Nothing else is inherited. Without any the text is white, 14px and
400 in the bundled font. `inherited` in the `computed` values of the scene JSON names the ones that came from an ancestor.

```kachel check
component Entry({title, detail})
  Column {
    color = #e2e8f0, size = 12px,
    Text { text = title, weight = 700, size = 14px },
    Text { text = detail },
  }
end
```

A line wider than its box is cut to it and ends in "…" (M7-15, ADR 0081). The box is the width the element gets: its
`width` or `max_width`, or the width a `Row` gives it when the text sets `min_width = 0px` and `shrink = 1`. A line
within 1 px of its box is not cut. The scene JSON keeps `props.text` whole and marks the cut with `computed.ellipsis`.

```kachel check
component Entry({title})
  Row { width = 160px,
    Text { text = title, min_width = 0px, shrink = 1, grow = 1, size = 14px },
  }
end
```

### Fonts

`font = "Name"` names a family of the project's `fonts/` directory (M7, ADR 0079, #178). The TTF and OTF files there are
found by the family name that each file gives, without regard to case; a subdirectory is not read. `font` is inherited
like `color`: a container's `font` is the font of the texts in it until one of them sets its own. `font = ""` is the
bundled font, DejaVu Sans. Each face of a family is read at the first text that uses it, and only the face that the
text chose.

```kachel check
component Labels()
  Column {
    font = "Kachel Mono",
    Text { text = "monospaced" },
    Text { text = "bold", weight = 700 },
    Text { text = "bundled", font = "" },
  }
end
```

```ttf file=fonts/KachelMono-Regular.ttf from=tests/golden/render/fonts/fonts/KachelMono-Regular.ttf
```

```ttf file=fonts/KachelMono-Bold.ttf from=tests/golden/render/fonts/fonts/KachelMono-Bold.ttf
```

- `weight` picks the face of the family that is nearest, by the rule of CSS: 400 and 500 try each other first, then the
  lighter faces, then the heavier ones; below 400 the lighter faces come first, above 500 the heavier ones. An upright
  face is taken before an italic one. There is no synthetic bold: a family without a bold face is drawn in its regular.
- A string literal `font = "Name"` that no face of `fonts/` has is W0018 at the literal, with the similar names of the
  project, and the bundled font is used. A name that is computed while the program runs (`font = name`, a font the user
  chose) is found in the same places; only one that is in none of them is warned about on stderr once
  per name (W0018), and drawn in the bundled font.
- A file of `fonts/` that cannot be read as a font is W0019 once, with its name and the reason. The other faces stay
  usable, and `check` does not fail. A program without `font` reads nothing in `fonts/`.
- A `.ttf` or `.otf` file directly in `fonts/` that is written, made or removed while the shell runs is a reload when the
  program uses `font`, as a shader file is: the state is kept. Font files are read again in each generation. Files in a
  subfolder and `.ttc` or `.otc` collections cause no reload of their own.
- The scene shows the family a text is drawn in as `computed.font` (the bundled family when it has none of its own), and
  the `font` prop as written. `computed.inherited` lists `font` when the text takes it from an ancestor.
- **System fonts (M7-14, #179).** A name that the project's `fonts/` does not have is looked up among the system's fonts
  next. Their directories are those of the fontconfig file (`$FONTCONFIG_FILE`, else `/etc/fonts/fonts.conf`, with its
  `include` and `dir` entries, and the prefixes `xdg` and `~`), or the usual ones (`/usr/share/fonts`,
  `~/.local/share/fonts`, `/run/current-system/sw/share/X11/fonts`) when there is no such file. `KACHEL_FONT_DIRS` (names
  separated by `:`) replaces all of them. A project face of a family shadows a system face of the same family. Every face
  of a `.ttc` collection is a face, and a system file is mapped, not read.
- **Headless runs read no system font** (`--headless`, `render`, `test`, a fake clock) unless `KACHEL_FONT_DIRS` is set.
  Tests and goldens set it to a directory of their own: `scripts/make-system-test-fonts.sh` makes the test fonts there.
- **Fallback for missing characters.** A character that the face of a text lacks is drawn in a system face that has it. The
  text is split into its grapheme clusters (a flag, an emoji sequence, a base with its marks stay together). A run of
  missing clusters is drawn in the first face, in the catalogue's order, that has all of its characters; when none has, each
  cluster goes to the first face that has its own. For an emoji the colour faces (CBDT, sbix, COLR, SVG) come first; for other
  text they come last. Once a run is in a family, the face of that family nearest to the weight of the text takes it when it
  has the characters, so a bold text takes a bold face whatever file sorts first. Control characters and the zero-width or
  bidi marks need no glyph and are never missing. A character no face has stays in the bundled font, which draws its own
  missing glyph, and is not searched again.
- **Emoji** in the bundled font are drawn by a system colour face when one has them. A font that the text names keeps the
  emoji it has. U+FE0E after a character asks for its plain form.
- **Variable fonts** (Noto Sans CJK) draw every `weight` of their range.
- `computed.font_fallback` lists the system families that drew characters of the text, in order of first use; it is absent
  when none did.
- `computed.ellipsis` is true on a text whose line is cut to its box ("Text values"); it is absent otherwise.
- **Limits.** There is no choice between the Chinese and the Japanese forms of a character
  by the language of the text: the family of the file decides (`Noto Sans CJK JP` draws `日` in the Japanese form). A font
  installed while the shell runs is seen after a restart: the system directories are read once per process and list.

## Paint

`paint: [Paint]` is painted from the first entry to the last, in the element's box with its `radius`. Paints take no room in
the layout, a border neither: `padding` makes the room.

| Paint | What it paints |
| --- | --- |
| `Fill(color)` | the box in one color |
| `Gradient(direction, colors)` | a linear gradient through evenly spaced colors, mixed in OKLab |
| `Border(width, color)` | a border inside the box, on all sides |
| `BorderTop`, `BorderRight`, `BorderBottom`, `BorderLeft` `(width, color)` | a border on one side |
| `Shadow({x, y, blur, spread, color})` | a shadow outside the box; nothing of it shows under the box |
| `Shader(PATH)`, `Shader(PATH, PARAMS)` | the box drawn by a WGSL file, with its parameters (ADR 0079) |
| `Shader(NAME)`, `Shader(NAME, PARAMS)` | the box drawn by a Kachel function, with its parameters (ADR 0083) |

- The `Direction` of a gradient is `Up`, `Down`, `ToLeft`, `ToRight`, `ToTopLeft`, `ToTopRight`, `ToBottomLeft` or
  `ToBottomRight`.
- A record written directly in `Shadow` may leave fields out: `x`, `y`, `blur` and `spread` are then 0px and `color` is
  `#00000040`. A field it does not have is `E0332`.
- A stack may hold the same paint more than once: two shadows, a gradient over a fill, two borders.
- Paints are ordinary values, so a function can return a stack. Write what several elements share as a function or as a
  component.

```kachel check
fn face(top: Color, bottom: Color): [Paint]
  [
    Shadow({y = 1px, blur = 3px}),
    Gradient(Down, [top, bottom]),
    Border(1px, #00000040),
    BorderTop(1px, #ffffff40),
  ]
end

component Panes()
  Row {
    gap = 8px,
    Box { width = 60px, height = 24px, radius = 4px, paint = face(#5a9bf5, #2f6be0) },
    Box { width = 60px, height = 24px, paint = [Fill(#1e293b), BorderLeft(2px, #38bdf8), BorderRight(1px, #334155), BorderBottom(1px, #334155)] },
  }
end
```

### Shaders

`Shader(NAME)` or `Shader(NAME, PARAMS)` with a top-level function NAME draws the box with Kachel code (ADR 0083, #191). The
function takes `(input)` or `(input, p)` and returns a premultiplied `Vec4`. `p` is the record of the parameters, typed by the
function. A WGSL file is the second way ("Shaders from WGSL files" below).

```kachel check
fn gloss(input, p: {strength: float, tint: Vec4})
  let k = input.pos.x / input.size.x
  p.tint * (p.strength * k)
end

component Pulse()
  state lit = false
  Box {
    width = 120px, height = 60px, radius = 12px,
    paint = [Shader(gloss, {strength = if lit then 0.6 else 0.0 end ~ Smooth, tint = #38bdf8ff})],
  }
end
```

`input` has these members:

- `pos`: the position in the box, in logical pixels from its top-left corner;
- `size`: the size of the box in logical pixels;
- `scale`: device pixels per logical pixel;
- `time`: the seconds since the surface was opened, from 0 again after 4096 s; 0 under Reduce Motion;
- `pointer`: the pointer in logical pixels relative to the box, and (-10000, -10000) while it is not on the surface.

The input has three forms: an open `input` (each field the body reads has its type), a closed record that names the fields
(`input: {pos: Vec2, size: Vec2}`), or the prelude's `ShaderInput`. A read of a field that is not there, or with another type,
is E0345 at the read. A `Length` arrives as a `float` in logical pixels, a `Color` as a `Vec4`, a vector as itself, an `int` as
an `int` and a `bool` as a `bool`. The parameters are checked where the call is written: a missing or wrong one is E0338, a
function of another shape is E0345.

Colours reach the shader premultiplied, and the element's opacity and rounded corners apply to the result.

Only a shader that reads `input.time` keeps its surface drawing, and only while the surface is visible: a shader that does not
read it leaves the surface at rest, and `settle` does not wait for the time. Only a shader that reads `input.pointer` is drawn
again when the pointer moves; the other shaders get 0 for both. A helper of the function reads `time` and `pointer` as the
function does: a helper that is given the whole `input` and reads only `pos` leaves the surface at rest, and one that reads
`input.time` keeps it drawing, as does a read in a pattern such as `let {time} = input`. A helper such as this one keeps the
surface drawing:

```kachel check
fn tick(input)
  input.time
end

fn pulse(input)
  vec4(tick(input), 0.0, 0.0, 1.0)
end

component Clock()
  Box { width = 40px, height = 20px, paint = [Shader(pulse)] }
end
```

A `~` on a `float`, `Length` or `Color` argument glides, as a property does (ADR 0079); on a vector it is E0327, since a
vector jumps. An `int` or a `bool` argument jumps. The path of a motion in `animations` is `paint[K].NAME`. Two paints of one
function glide into each other in a stack, as two of one file do; two of one function with other parameter types cross-fade.
Under Reduce Motion the floats and colours glide, a length jumps, and a stack of shaders glides too.

An edit of the function or of a helper it calls, also in another package, is a reload with the state kept, like any edit of
the program. A faulty one (E0345, E0346, or a type error) keeps the running look, prints its diagnostic and shows it in
`reload.status`, until a good version is saved.

- E0338: a shader parameter is missing, unknown or of the wrong type.
- E0339: a shader call is written in a form that is not allowed.
- E0345: the function has another shape, a read of an input field that is not there or has another type, or a paint reads
  `content` (it exists only in an effect).
- E0346: the function uses a form that the GPU does not take ("What runs on the GPU" below).

### What runs on the GPU

The function is translated to WGSL and drawn on the GPU. `kachel dump PATH --stage=wgsl [--function NAME]` shows that text.
The GPU subset (ADR 0083, #191, #192):

| Form | On the GPU |
| --- | --- |
| numbers, `bool`, `Length`, `Color`, vectors | yes; `noise` too (`math.noise`) |
| `let`, `var`, assignment, `x.f = v` and `v.x = v` on a `var` | yes |
| `if`, blocks, `return` (also early, in a branch) | yes |
| `while c do ... end`, `for i in range(a, b) do ... end` | yes; `break`, `continue` too, also nested |
| `match` with literals, variables, guards, records, tuples, payload-free enums | yes, tried in order |
| records and tuples, `==` on them and on enums | yes |
| helper functions, also of another package, and generic ones (one shader per type) | yes |
| `Shader(looks.fade, ...)` of a `pub` function of another package | yes; a private one is E0208 |
| functions of `std/math` (`kachel doc std/math` says which) | yes |
| strings, arrays, maps, enums with payload (`Option`, `Result`), closures and functions as values | no, E0346 |
| recursion, direct or through others (`f -> g -> f` is named) | no, E0346 |
| `try`, `panic`, `assert`, `print`, `state`, services, elements, components | no, E0346 |

The refusal is at the expression that uses the form, labelled at the `Shader` call. The same function stays allowed
outside a `Shader` call. A `range(a, b)` is a loop head only: as a value it is refused.

What differs from the CPU:

- Integers are 32-bit on the GPU and wrap there; the CPU works in 64 bits and panics on overflow (E0501), as it does
  for a `/` or `%` by zero (E0502). On the GPU `x / 0` is `x` and `x % 0` is `0`.
- `int(x)` saturates on the GPU, and gives 0 for NaN; the CPU panics for NaN or a value outside 64 bits.
- A `float` has 32 bits on the GPU; a literal outside them is E0346, as an `int` literal is. `is_finite` tests the `f32`
  range. `math.noise` runs in `f32` and gives 0 outside it; its values agree with the CPU to rounding (a few 10^-7).
- A loop must end: one that never does hangs the GPU. Only `while true` without a `break` or `return` is refused (E0346).
- `round` rounds half away from zero on both sides, and `pow` takes a negative base with a whole exponent on both.

### Shaders from WGSL files

Take a WGSL file for a ready-made shader, or for something the Kachel subset lacks ("What runs on the GPU"); otherwise write a
Kachel function, above.

`Shader(PATH)` or `Shader(PATH, PARAMS)` draws the box with a WGSL file of the project. PATH is relative to the project root;
an absolute path, or one that leaves the root with `..`, is E0336. The parameters are a record, each member given once and by
name:

```kachel check
component Glow()
  Box {
    width = 120px, height = 60px, radius = 12px,
    paint = [Fill(#1e293bff), Shader("gloss.wgsl", {strength = 0.6, tint = #38bdf8ff}), Border(1px, #e2e8f0ff)],
  }
end
```

```wgsl file=gloss.wgsl
struct Params {
    strength: f32,
    tint: vec4f,
}

// A highlight that is strongest at the top of the box and fades to nothing at the bottom.
fn paint(in: Input, p: Params) -> vec4f {
    let gloss = p.strength * (1.0 - in.pos.y / in.size.y);
    return p.tint * gloss;
}
```

The file has the function `fn paint(in: Input, p: Params) -> vec4f`. `Params` is a struct whose members have these types:

| WGSL member | Kachel value |
| --- | --- |
| `f32` | a `float`, or a `Length` (logical pixels) |
| `i32` | an `int` |
| `u32` | a `bool` (0 or 1 in the shader) |
| `vec4f` | a `Color` |

A file without parameters is `fn paint(in: Input) -> vec4f`, written `Shader(PATH)`. `Input` has the members listed in
"Shaders" above.

Only a shader that reads `in.time` or `in.pointer` is drawn again, as in "Shaders". Two shader paints of the same file glide
into each other in a stack, as two of one Kachel function do; an `int` or a `bool` member jumps. A change of the file while
the shell runs is reloaded like an edit of the program: the file is watched (#173), and a faulty one keeps the running look
and reports its diagnostic in `reload.status`. The file of a fixed `Image` path is reloaded the same way when it is written or
removed (#177).

- E0336: a shader file cannot be read.
- E0337: a WGSL error in a shader file.
- E0340: a shader file is not of the kind it is used as.

### Effects

`effect = Shader(NAME, PARAMS, {margin = LENGTH})` with a top-level function NAME draws the element with Kachel code, as a
paint does (ADR 0083, #194). The function takes `(input, p)` and returns a premultiplied `Vec4`. Its input has the members of a
paint's input and `content`, the picture that a WGSL effect ("Effects from WGSL files") reads with `content(pos)`:
`input.content(p)` samples it at a point, in logical pixels from the box's top-left corner. A helper may be given
`input.content` or the whole input:

```kachel check
fn sample(f, pos)
  f(pos)
end

fn fade(input, p: {amount: float})
  let picture: Vec4 = sample(input.content, input.pos)
  picture * p.amount
end

component Fade()
  Box {
    width = 120px, height = 60px, radius = 12px, paint = [Fill(#1e293bff)],
    effect = Shader(fade, {amount = 0.8}, {margin = 12px}),
  }
end
```

- The effect is drawn over the box and its `margin` on every side, which is room for a halo or a shadow: `input.pos` is
  negative in the margin. Nothing is drawn beyond the margin, and `content` is transparent where the picture does not reach.
- The result is not clipped to the rounded corners: the function decides what is drawn outside the box.
- The opacity of the element and of its ancestors multiplies the result; the picture inside is at full opacity.
- A child that is on its own surface (a popup, a panel or a window) is not part of the picture.
- Layout does not change. A `margin` is a length, and a computed one below 0 counts as 0px; a literal one below 0 is E0329.
  Hit testing does not change; `hover`, `starting`, `exiting` and nesting work as for an effect of a file, below.
- Its floats, lengths and colours glide with `~`, as those of a shader paint do. The content of an effect is drawn again only
  when it changes: a parameter that glides does not draw it again.
- The input is typed by the `Shader` call, as a paint's is; a function that no call in the program uses takes
  `input: EffectInput`.
- `content` exists only in an effect. A paint that reads it is E0345, at the call, with a note at the read.
- On the GPU `content` is the only function value: a named function or a lambda that is handed to a helper is E0346,
  and so is an `if` between function values. A call of `content` samples the picture; any other call of a function value
  is refused.
- `kachel test` runs the function as an ordinary function, so a test can give it a `content` of its own, a lambda:

```kachel check
fn fade(input, p: {amount: float})
  input.content(input.pos) * p.amount
end

component Fade()
  Box { width = 10px, height = 10px, effect = Shader(fade, {amount = 0.5}, {margin = 4px}) }
end

test "a fade halves a picture of its own"
  let input = {pos = vec2(1.0, 2.0), size = vec2(10.0, 10.0), scale = 1.0, time = 0.0, pointer = vec2(0.0, 0.0),
    content = fn(q: Vec2): Vec4 vec4(0.5, 0.25, 0.0, 1.0) end}
  assert(fade(input, {amount = 0.5}) == vec4(0.25, 0.125, 0.0, 0.5))
end
```

```kachel error=E0345
fn fade(input, p: {amount: float})
  input.content(input.pos) * p.amount
end

component Paint()
  Box { width = 10px, height = 10px, paint = [Shader(fade, {amount = 1.0})] }
end
```

### Effects from WGSL files

`effect = Shader(PATH, PARAMS)`, or `Shader(PATH, PARAMS, {margin = LENGTH})`, draws the element with a WGSL file of kind
effect (#174, ADR 0079). The file has the function `fn effect(in: Input, p: Params) -> vec4f`, or `fn effect(in: Input)`, and
it reads `content(pos)`: the picture of the element, its children and their shadows, at `pos` in logical pixels from the box's
top-left corner (`in.pos`). Its result is drawn in place of the element:

```kachel check
component Fade()
  Box {
    width = 120px, height = 60px, radius = 12px, paint = [Fill(#1e293bff)],
    effect = Shader("fade.wgsl", {amount = 0.8}),
  }
end
```

```wgsl file=fade.wgsl
struct Params {
    amount: f32,
}

// The picture of the element and its children, at the amount: the whole element is drawn at this opacity.
fn effect(in: Input, p: Params) -> vec4f {
    return content(in.pos) * p.amount;
}
```

- The margin, the drawing, the clipping, the opacity, the layout and the redrawing of an effect are as for a Kachel effect,
  above.
- Its floats, lengths and colours glide with `~`, as those of a Kachel effect do; another file is switched at once.
- E0340 names a file that is not of kind effect, and E0339 a call in another form.

### Effects on a popup

A `Popup` takes an `effect` as a `Panel` does (ADR 0083, point 9): a file or a Kachel function, with the same `hover`,
`starting` and `exiting` blocks. Its `margin` grows the popup's surface on each side, so the effect has room outside the box:

```kachel check
fn halo(input, p: {amount: float})
  let c = input.content(input.pos)
  c + vec4(0.25, 0.55, 1.0, 1.0) * (1.0 - c.w) * p.amount
end

component Tip()
  Popup { placement = Below,
    effect = Shader(halo, {amount = 1.0}, {margin = 8px}),
    starting = { effect = Shader(halo, {amount = 0.0}, {margin = 8px}) ~ Ease(300ms) },
    Text { text = "tip", padding = 8px, radius = 6px, paint = [Fill(#1e293bff)] },
  }
end
```

- The content keeps its place beside its anchor, its size and its bounds: with and without the margin a program, and an
  agent that reads the tree, see the same places. Only the picture is larger. Placement, and the slide at the edge of the
  output, use the content alone, so the margin may leave the output.
- The margin is the largest `margin` of the effects of the popup: its own, and those of its `hover`, `starting` and `exiting`
  blocks. So the surface keeps its room while the popup opens, hovers and closes. A popup without an effect has the surface
  it had before.
- A press in the margin is a press outside the popup: it dismisses the popup as a press outside does, and no node of the popup
  gets it. Hovering the margin hovers nothing of the popup.
- A panel's surface does not grow: its effect is cut at the panel's edge.

### Images

`Image(PATH)`, or `Image(PATH, {slice = LENGTH, fit = FIT})`, draws a PNG, JPEG, WebP or SVG file in the box, as one entry of the
paint stack (M7, ADR 0079, #175, #176). PATH is relative to the project root, as for `Shader`. A picture never sets the
size of its element: the box is the element's, and the picture is drawn in it. A file over 64 MiB is not read: it fails with
`the file is larger than 64 MiB` (W0017 at a computed path, E0336 at a fixed one, #182).

The format is found by the content of the file, not its name (M10, ADR 0091). A JPEG is baseline or progressive, grey
or CMYK (a CMYK file is drawn as RGB); a WebP is lossy, lossless, or either with alpha. The EXIF orientation of a JPEG
is applied, and color profiles are ignored: a picture is taken as sRGB. A side is at most 16384 pixels. An animated
WebP and an AVIF file are refused, and a cut JPEG or WebP is broken, with its reason.

A computed picture is kept as large as its element shows it, in device pixels (M10, ADR 0091, #223): one much larger is
made smaller when it is read, to the smallest mip level that covers the box (a box counts as at least 256 x 256). A
picture that is shown larger is read again, and the old one stays until the new one is ready. Fixed pictures are kept
whole, so many photos belong in computed paths. The scene shows the file's size as `size`, and `decoded` only when the
picture is kept smaller.

A picture can also be the `Bytes` that `icons.pixels` made from raw pixels, for example the pixels that a notification
sends (`Image(icons.pixels(data, width, height, stride, icons.Rgba, 128))`, ADR 0106, #268). `Image` takes a `Bytes`
or a path, as the first argument decides. The pixels are read at once, so the first frame shows them: the same pixels
share one picture. A broken picture (sizes that do not fit the data, or a side over 4096) is failed with its reason
(W0017, once per picture), and a `Bytes` that `icons.pixels` did not make is failed too. `fit` and `slice` are the same
as for a file. The scene shows such a picture as `pixels`, its `size` and no file.

```kachel check
component Pictures()
  Row {
    gap = 8px,
    Box { width = 60px, height = 60px, radius = 8px, paint = [Fill(#1e293bff), Image("photo.png", {fit = Contain})] },
    Box { width = 30px, height = 30px, paint = [Image("frame.png", {slice = 3px})] },
  }
end
```

```png file=photo.png from=tests/golden/render/images/photo.png
```

```png file=frame.png from=tests/golden/render/images/frame.png
```

`on_load` is a prop of every element: a function `fn(r) -> ()` that is called with a `Result[(), string]` once the pictures in
the element's own `paint` can all be shown (`Ok(())`), or when one cannot (`Err`, with the reason of W0017). It is called
again when the paths or the outcome change, not when a file is only read again, and never without a picture. What it changes is
in the same frame as the picture. So a program can prepare a picture unseen, with `opacity = 0.0`, and show it when it is
there (M10, ADR 0091; `examples/bar/wallpaper` changes the wallpaper this way):

```kachel check
component Photo({path})
  state loaded: Option[Result[(), string]] = None
  Column {
    Box {
      width = 160px, height = 90px, paint = [Image(path, {fit = Cover})],
      opacity = if loaded == Some(Ok(())) then 1.0 else 0.0 end ~ Ease(500ms),
      on_load = fn(r) loaded = Some(r) end,
    },
    match loaded
      Some(Err(why)) => Text { text = why }
      _ => Text { text = "" }
    end,
  }
end
```

An SVG is drawn at the size it is shown, so it stays sharp at every size and scale. Its natural size is its `width` and
`height`, or its view box:

```kachel check
component Vectors()
  Row {
    gap = 8px,
    Box { width = 48px, height = 48px, paint = [Image("icon.svg")] },
    Box { width = 48px, height = 48px, radius = 8px, paint = [Fill(#1e293bff), Image("icon.svg", {fit = Cover})] },
  }
end
```

```svg file=icon.svg from=tests/golden/render/svg_images/icon.svg
```

- `fit` places the picture in the box: `Stretch` (the default) covers the whole box, `Contain` draws the largest centred
  part with the picture's own ratio, and `Cover` the smallest part with that ratio that fills the box, cut at its edges.
  `Stretch` is also a variant of `Align`; as the value of `fit` it is the variant of `Fit`.
- `slice` (default `0px`) draws nine slices: the corners keep `slice` logical pixels on the surface and `slice` pixels of
  the picture, the edges are stretched along one axis and the middle along both. A slice over half of the box or of the
  picture is reduced to that half. With a slice `fit` has no effect.
- The corners of the box are rounded by its `radius`, and the opacity of the element applies to the picture.
- A picture is drawn with its mip levels, so a picture drawn much smaller than it is averages its pixels instead of
  shimmering. Every PNG colour type and bit depth is read. The format is found from the content, not the name: a PNG is
  read as pixels, and a file whose text starts with `<` is an SVG.
- An SVG is rasterised by `resvg` at the size it is shown in device pixels, so it is sharp at scale 2 too. While its
  size glides it is stretched, and it is made again when the size rests, or when a side is over twice the raster's. An
  SVG reads no other file and no network: an `<image>` in it is not drawn. `<text>` draws nothing, as an SVG has no
  font: turn its text into paths before you use the file. The scene shows the natural size of an SVG in logical pixels,
  `size` as decimals.
- `Image(BYTES)` takes the `Bytes` of `icons.pixels` (ADR 0106). An argument of `Image` without an annotation is a
  `string`, the type of its first use, so a parameter that takes pixels is annotated: `fn(d: Bytes) Image(d) end`.
- A string literal in `Image(...)` without interpolation is a fixed path: it is read when the program is checked, and a
  missing, unreadable or broken file is E0336 at the literal, with the reason. Any other string is a computed path: it is
  read the first time the picture is drawn, from the project root, as an absolute path, or with `~/` below the
  home directory (M10, ADR 0093). A picture that cannot be read
  draws nothing, and the scene shows its `state` as `failed`.
- In a stack, two pictures of one path glide their `slice` into each other, as the lengths of other paints do; another
  path cross-fades. Under Reduce Motion the slice jumps.
- The scene shows a picture as `{"Image": {"file", "fit", "slice", "size", "state"}}`, with `size` the picture's own size
  in pixels once it is read and `state` `ready` or `failed`.
- E0332: `Image` has no option of that name. E0336: a fixed picture cannot be read (a broken SVG is `broken SVG image`,
  with the parser's reason). E0339: the call is not written as `Image(PATH)` or `Image(PATH, {...})` with a record
  literal of options.

A computed path (`Image(name)` with a value from `state`, a `let` or a parameter) is read on a worker thread, not in the
frame. Until the read is done its `state` is `loading` and nothing is drawn; the loop takes the result in its next
iteration and draws the picture, or the `state` is `failed` and nothing is drawn. A failed picture prints one warning on
stderr, `warning[W0017]: cannot show the image ...` with the reason (`kachel explain W0017`). A picture is read again when
an element shows it again. A fixed picture is ready in the first frame. An SVG over 512 device pixels a side is rastered
on a worker on a display; the element draws its last raster stretched until the new one is there.

While the shell runs, a computed picture is read again when its file is written: the directory of the file is watched,
inside the project or outside it, for as long as the picture is shown. The old picture stays until the new one is ready,
without a reload, and a broken file prints W0017 again. A file that is missing is read when it appears. A fixed picture
whose file changes is a reload, like a shader file; `--no-reload` turns both off. A text in an SVG draws nothing, so
turn it into paths before you use the file.
- E0336 is not raised for a computed path: a computed picture that cannot be read or is larger than the device's
  texture size (over `max_texture_dimension_2d`) is `failed`, with W0017.

## Opacity and transforms

`opacity` (0.0 to 1.0; a literal outside is `E0331`) applies to the element and its children. `translate_x` and `translate_y`
move the element by a length, `scale` scales it about its centre (`1.0` is its size). They change paint only: the layout does
not move, and the children go along. The element is hit where it is drawn; the scene JSON shows that box as `painted` when it
differs from `bounds`.

```kachel check
component Lifted()
  Box { padding = 8px, opacity = 0.9, translate_x = 2px, translate_y = -2px, scale = 1.05, paint = [Fill(#334155)], Text { text = "up" } }
end
```

## Hover and pressed: a button

There is no button element: every element takes `on_click`, and `hover` and `pressed` are blocks of properties that replace
the base values while the pointer is over the element or presses it. `pressed` wins over `hover`; see also `focused` below.

```kachel check
import "kachel/palette" as p

component TextButton({text, active = false, on_click})
  Box {
    on_click = on_click, padding_x = 8px, padding_y = 4px, radius = 4px, color = p.white,
    paint = [Fill(if active then p.sky_600 else p.slate_700 end)],
    hover = { paint = [Fill(p.slate_600)], color = p.sky_200 },
    pressed = { scale = 0.95 },
    Text { text },
  }
end

component Demo()
  state count = 0
  TextButton { text = "clicked {count}", on_click = fn() count = count + 1 end }
end
```

- A block is written directly as the value (`E0333` otherwise). It may not hold handlers, `id`, `text`, `place` or another
  block (`E0334`).
- A block reaches the children only through the inherited text values, as `color` does here.
- Program code cannot read this state; `on_hover` is for program logic (`kachel doc guide surfaces`). The inspector drives it
  (`pointer`), and the scene JSON lists a node's `modifiers`, each with `active`.
- `starting` and `exiting` are blocks too: see the `motion` guide.

## Focus: a `focused` look

The block `focused = { ... }` gives the look of an element that has the keyboard focus. It is shown after Tab, Enter or Space,
and not after a press with the pointer (the surfaces guide, Focus). Where blocks overlap, the later one wins: `pressed` over
`focused`, and `focused` over `hover`.

```kachel check
component Choice({label})
  Box {
    focusable = true, padding_x = 8px, radius = 6px, paint = [Fill(#333333)],
    focused = { paint = [Fill(#333333), Border(2px, #ffffff)] },
    Text { text = label },
  }
end
```

## Colors and themes

`kachel/palette` has the Tailwind v3 palette as `Color` constants (`p.slate_800`, `p.white`, `p.transparent`). A theme is an
ordinary package with a `state` for the choice and a `derived` value for the colors: see the `theming` guide.

```kachel run
import "kachel/palette" as p

let surface = [Fill(p.slate_800), Border(1px, p.slate_600)]

pub fn main()
  print(surface)
end
```

```output
[Fill(#1e293b), Border(1px, #475569)]
```

## Derived colors

`std/color` makes colors from other colors (ADR 0092): `mix`, `opacity`, `lighter` and `darker`, and `parse` for a
`#rrggbb` or `#rrggbbaa` text. A hover color is the base color made lighter, and a translucent border is an opacity.

```kachel check
import "std/color"
import "kachel/palette" as p

component Chip({text})
  Box {
    color = p.white, padding_x = 8px, padding_y = 4px, radius = 4px,
    paint = [Fill(p.sky_600), Border(1px, color.opacity(p.white, 0.25))],
    hover = { paint = [Fill(color.lighter(p.sky_600, 0.12)), Border(1px, color.opacity(p.white, 0.25))] },
    Text { text },
  }
end
```

- `lighter` and `darker` move the perceived lightness; a negative amount changes nothing.
  `mix(a, b, t)` is `a` at 0 and `b` at 1.
- Reference: `kachel doc std/color`.

## Schemes from a color

`kachel/material` makes a Material 3 scheme from one color (ADR 0092): `from_color(color, style)` gives a record with
the roles `light` and `dark`, and each role, such as `primary`, `on_primary` or `surface`, is a `Color`. The styles are
`TonalSpot` (the usual one), `Vibrant`, `Content` and `Monochrome`. A bar that takes its colors from a scheme:

```kachel check
import "kachel/material"
import "kachel/shell"

-- The colors of the bar come from one seed color: `dark` is the scheme of a dark theme.
let roles = material.from_color(#6750a4, material.TonalSpot).dark

component Bar()
  Box {
    paint = [Fill(roles.surface)],
    color = roles.on_surface,
    padding_x = 8px,
    justify = Center,
    Text { text = "clock" },
  }
end

pub fn main()
  shell.each_output(fn(o)
    shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {})
  end)
end
```

A theme does not have to use a scheme: it may write its own record of roles by hand, with names of its own.

### Schemes from a picture

`material.from_picture(path, style)` is a source (M10, ADR 0092): `Pending` while the picture is read, then `Ok` with
the scheme of its color, or `Err` with the reason, as for `Image`: a missing, broken or text file. A path is as for
`Image`: relative to the project, absolute, or with `~/`. The color is chosen from a small copy of the picture, with no
side over 128 pixels, beside the program; the loop waits for it, so a headless run is deterministic. A picture is read
once: another style of the same path gives its colors without a second read. A picture without a usable color, such as a
gray one, gives `Monochrome`, which has grays.

`material.load_picture(path, style, callback)` is an action: it calls `callback` once, with the same `Result`. A
program that waits for it changes the picture and the colors together, and keeps both when the picture is broken (not
allowed in a binding or `derived` value, E0510):

```kachel check
import "kachel/material"
import "kachel/shell"

component Bar()
  state path = "photo.jpg"
  state scheme = material.from_color(#5e81ac, material.TonalSpot)
  state problem = ""
  let change = fn(to: string, colors: material.Scheme)
    path = to
    scheme = colors
    problem = ""
  end
  let refuse = fn(why: string) problem = why end
  Row { gap = 8px, paint = [Fill(scheme.dark.surface)], color = scheme.dark.on_surface,
    Box {
      width = 50px, height = 30px, paint = [Image(path)],
      on_click = fn()
        material.load_picture("other.jpg", material.TonalSpot, fn(r)
          match r
            Ok(s) => change("other.jpg", s)
            Err(e) => refuse(e)
          end
        end)
      end,
    },
    Text { text = problem },
  }
end

pub fn main()
  shell.each_output(fn(o)
    shell.bar({output = o.name, anchor = Top, height = 30px}, Bar {})
  end)
end
```

Reference: `kachel doc kachel/material`.
