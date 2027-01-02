# Theming

One place for the colors of a shell: chosen by the user, computed from a wallpaper, gliding when they change, remembered.

There is no theme mechanism in the language (ADR 0089). A theme is an ordinary package with a `state` for the choice and a
`derived` value for the colors. `examples/bar` has all of this at work: the packages `theme`, `catppuccin` and `wallpaper`,
and the window `picker.kl` (a window since #256). Copy them and change the names.

## A theme package

Name the colors by what they are for, not by how they look. A component then reads `theme.colors.ground` and never a literal,
and a new theme is one more value of the same record type. In a shell this is the file `theme/theme.kl`, used with
`import "theme"`:

```kachel check
--- The colors of the shell by what they are for.
pub type Colors = {ground: Color, text: Color, button: Color, accent: Color, on_accent: Color}

let night: Colors = {ground = #1e1e2e, text = #cdd6f4, button = #313244, accent = #cba6f7, on_accent = #11111b}
let day: Colors = {ground = #eff1f5, text = #4c4f69, button = #ccd0da, accent = #8839ef, on_accent = #ffffff}

--- What the user chose.
pub state dark = true

--- The colors of the choice: every component reads these.
pub derived colors = if dark then night else day end

--- How a color glides to the next theme.
pub let glide = Ease(300ms)

pub fn toggle_dark()
  dark = not dark
end

component Toggle()
  Box {
    id = "toggle", padding_x = 8px, radius = 6px, on_click = toggle_dark,
    paint = [Fill(colors.accent)] ~ glide,
    Text { text = if dark then "Dark" else "Light" end, color = colors.on_accent ~ glide },
  }
end
```

- A `pub state` of a package is read everywhere and set only in its own package, so give it functions such as `toggle_dark`.
- `state.get path=theme` shows the choice and the colors of a running shell, and `state.set path=theme name=dark value=false`
  changes it (`inspector` guide).

## A theme by hand

A hand-written theme is one record, as `night` above. To change a theme a little, copy it: `{night with accent = #f38ba8}`.
Several themes are an `enum` and a `match`. Whether text is readable is a rule that a test can hold for every theme:

```kachel check
import "std/math"

type Colors = {ground: Color, text: Color}

pub enum Name
  Night
  Rose
end

pub fn colors_of(name: Name): Colors
  match name
    Night => {ground = #1e1e2e, text = #cdd6f4}
    Rose => {ground = #faf4ed, text = #575279}
  end
end

-- The contrast of WCAG 2, from 1 to 21: text needs 4.5.
fn contrast(a: Color, b: Color): float
  let (x, y) = (luminance(a), luminance(b))
  (max(x, y) + 0.05) / (min(x, y) + 0.05)
end

fn luminance(c: Color): float
  let v = vec4(c)
  0.2126 * linear(v.x) + 0.7152 * linear(v.y) + 0.0722 * linear(v.z)
end

fn linear(channel: float): float
  if channel <= 0.04045 then channel / 12.92 else math.pow((channel + 0.055) / 1.055, 2.4) end
end

test "text is readable in every theme"
  for name in [Night, Rose] do
    let c = colors_of(name)
    assert(contrast(c.text, c.ground) >= 4.5)
  end
end
```

`kachel test PATH` runs it. `examples/bar/theme/theme.kl` holds the rule for every pair of its colors.

## A theme from a picture

`kachel/material` makes a scheme from a color or a picture (`styles` guide). Map its roles to your own names in one function:

```kachel check
import "kachel/material"

type Colors = {ground: Color, text: Color, accent: Color, on_accent: Color}

state dark = true
state scheme = material.from_color(#5e81ac, material.TonalSpot)
state problem = ""

derived colors = of_roles(if dark then scheme.dark else scheme.light end)

fn of_roles(r: material.Roles): Colors
  {ground = r.surface, text = r.on_surface, accent = r.primary, on_accent = r.on_primary}
end

--- Takes the colors of the picture at `path`; a picture that cannot be used changes nothing.
pub fn use_picture(path: string)
  material.load_picture(path, material.TonalSpot, fn(r) got(r) end)
end

fn got(r: Result[material.Scheme, string])
  match r
    Ok(s) => take(s)
    Err(why) => refuse(why)
  end
end

fn take(s: material.Scheme)
  scheme = s
  problem = ""
end

fn refuse(why: string)
  problem = why
end
```

The scheme has light and dark at once, so changing between them computes nothing. To change a wallpaper and its colors in the
same frame, wait for both: the colors from `load_picture`, the picture from `on_load` (`styles` guide, "Images").
`examples/bar/wallpaper` does that, with a number for each choice, so that the last of several quick ones wins.

## The transition

Put the same motion on every color: `color = theme.colors.text ~ theme.glide`, and on the whole list for a paint:
`paint = [Fill(theme.colors.ground)] ~ theme.glide`. All surfaces share one frame clock, so they glide together, whatever
changed the theme. A hover color can come from the theme too: `Fill(color.lighter(theme.colors.button, 0.12))`. Look at the
transition with `kachel inspect record do=state.set path=theme name=dark value=false frames=6 --out strip.png`.

## Remembering the choice

Keep the choice in a file of `fs.state_dir()`. `fs.read` in a top-level `let` runs before the first frame, so the shell starts
in the remembered colors and never shows others. Remember the computed colors too: a scheme from a picture is then there at
once.

```kachel check
import "kachel/material"
import "std/fs"
import "std/json"

type Memory = {dark: bool, scheme: material.Scheme}

let default: Memory = {dark = true, scheme = material.from_color(#5e81ac, material.TonalSpot)}
let file = "{fs.state_dir()}/my-shell/theme.json"
let remembered = recall(fs.read(file))

pub state dark = remembered.dark
pub state scheme = remembered.scheme

pub fn toggle_dark()
  dark = not dark
  remember()
end

fn remember()
  let memory: Memory = {dark = dark, scheme = scheme}
  fs.write(file, json.encode(memory), written)
end

fn written(r: Result[(), string])
  match r
    Ok(_) => ()
    Err(why) => print("the choice is not remembered: {why}")
  end
end

-- Without a file, or with one that is not a memory, the shell starts in its default theme.
fn recall(text: Result[string, string]): Memory
  match text
    Ok(text) => decoded(text)
    Err(_) => default
  end
end

fn decoded(text: string): Memory
  let memory: Result[Memory, string] = json.decode(text)
  match memory
    Ok(memory) => memory
    Err(_) => default
  end
end
```

- `fs.write` leaves the old file or the new one, never a part, and makes missing directories.
- After a change of the record type an old file fails to decode, and the default theme is used.
- A remembered wallpaper can be gone: its `on_load` gets the `Err`, and the remembered colors stay.

The settings of the bar (the clock, the edge of the bar, the toasts and the battery levels) are a file of the same kind, with
its own rules for a broken file: see `docs/guides/settings.md`.
