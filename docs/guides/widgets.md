# Foreign widgets

Add a widget that somebody else wrote to your shell: copy its package into the project, import it, and place its component.

There is no plugin system (ADR 0089). A shell is code, and a widget is a package: a directory with `.kl` files. Nothing is installed or
registered.

## Adding one

1. Copy the directory into your project, for example to `ext/meter`. A directory of its own for foreign packages keeps them apart from
   yours.
2. Import it by its path from the project root, `import "ext/meter"`, and use it as `meter`. `import "ext/meter" as gauge` gives it another
   name when `meter` is taken.
3. See what it offers: `kachel query symbols ext/meter` prints its items with their types; the `---` comments in the files explain them.
4. `kachel check .` tells what does not fit, for example an import that is missing.

A running shell takes the package in with the next reload; it does not have to be started again.

This is a whole widget, `ext/meter/meter.kl`:

```kachel check
--- A meter: a value from 0 to 1 as a filled bar.

import "std/math"

--- The colors of a meter and how it moves; the shell gives them.
pub type Look = {track: Color, fill: Color, glide: Motion}

--- A meter of `width`, filled to `value` (0 to 1).
pub component Meter({id, value, width, look})
  Box {
    id, width, height = 6px, radius = 3px, paint = [Fill(look.track)],
    Box {
      width = px(float(width) * math.clamp(value, 0.0, 1.0)) ~ look.glide, height = 6px, radius = 3px,
      paint = [Fill(look.fill)],
    },
  }
end
```

And this is its place in the shell:

```text
import "ext/meter"

let look: meter.Look = {track = #313244, fill = #cba6f7, glide = Ease(200ms)}

component Load({value})
  meter.Meter { id = "load", value, width = 80px, look }
end
```

## When it imports other packages

All paths but `std/...` and `kachel/...` are relative to the root of *your* project, also in the files of the widget. A widget that says
`import "theme"` gets your package `theme`, and `kachel check` tells which names it misses there. A widget of several packages that says
`import "meter/scale"` must be at `meter`, or you change its imports. Paths that go wrong are `E0207`.

Prefer a widget that takes its colors as props, as `Meter` does; it fits every theme.

## Before you run it

A package can do all that your shell can: start programs, read and write files, talk to D-Bus. There is no sandbox. Read it first; its
imports tell most of it, because nothing is reachable without one:

```sh
grep -rhn '^import' ext/meter | sort -u
```

`std/proc`, `std/fs`, `kachel/dbus` and `kachel/niri` are the ones to look at. Then look at it without a session:
`kachel run --headless` with `--fake` for the services it uses shows it on no real screen, and `kachel inspect fake.log` lists what it asked of
them (`kachel doc guide inspector`).

## Writing one for others

- One directory, a `---` package doc at the top, `pub` only on what a shell needs, and a `---` comment on each `pub` item.
- Colors, sizes and motions are props or one record. Import no `theme` of your own.
- State that belongs to one widget is `state` in the component; a `state` of the package is shared by all of its uses.
- A service that must be started in `main` is a `pub fn start()`; say so in the package doc. `kachel/power` and `examples/bar/network` are
  packages of this kind; `kachel/power` is built in, the network is copied from the example.
- `test "name"` blocks travel with the package, and `kachel test` of the shell runs them.
