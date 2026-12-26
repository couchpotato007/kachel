# Icons

`kachel/icons` finds the file of an icon by its name, by the freedesktop icon theme rules (ADR 0106). A notification or
a tray item names its icon (`firefox`); `find` gives the file, and `Image` draws it. Icons that are not found are
`None`: the program decides what to show.

## Finding an icon

`find(name, size, scale)` gives `Option[string]`: the file of the icon at `size` logical pixels on an output of scale
`scale`, in the theme (see below). A binding that calls it is evaluated again when the theme changes, and when its own
inputs change.

```kl
import "kachel/icons"

-- The picture of an icon by its name, or a red box when the theme has no such icon.
fn icon_paint(name: string): Paint
  match icons.find(name, 24, 1.0)
    Some(path) => Image(path)
    None => Fill(#dc2626ff)
  end
end

component Launcher()
  Row { gap = 8px,
    Box { width = 24px, height = 24px, paint = [icon_paint("firefox")] },
    Text { text = "Firefox" },
  }
end
```

`find_in(dir, name, size, scale)` searches the directory `dir` of the program first: its themes, then its files. An
empty `dir` is none. The name can also be an absolute path or a `file://` URL of an image file; a name with a `/` or
`..` in it is `None`.

## The theme

The theme is the one that the GTK settings of the user name: `gtk-icon-theme-name` in the `[Settings]` section of
`gtk-4.0/settings.ini` in the config directory, else the same file of `gtk-3.0`, else `hicolor`. Quotes and spaces
around the name are left out. A missing file is no error. `icons.theme()` gives the theme that is searched now.

A change of the settings file reaches every call of `find` in a running shell, so the icons change with the settings. A
theme that is set only with `gsettings` is not seen: write `gtk-4.0/settings.ini`, or call `set_theme`.

`set_theme(name)` is an action: it searches the theme `name` from now on, and replaces the theme of the settings. `""`
gives the theme back to the settings. It is an action, so it is not allowed in a binding or a `derived` value (E0510);
call it from a click or another handler. When the theme is not installed, only `hicolor` and the files directly in the
icon directories and in `pixmaps` are searched.

## The directories

A theme is searched in the icon directories of the user and the system: `$XDG_DATA_HOME/icons` (default
`~/.local/share/icons`), `~/.icons`, `icons` in each directory of `$XDG_DATA_DIRS`, then the files directly in
`pixmaps`. A theme spread over several of them is read from all of them, with the `index.theme` of the first one.

A headless run (`--headless`, `kachel render`, a fake clock) has no icon directories of its own: it searches only the
directories of `KACHEL_ICON_DIRS` (separated by `:`), and it reads the settings only when that variable is set. Without
it every icon is `None`, so that the pictures of a test do not depend on the machine. A run on a display uses
`KACHEL_ICON_DIRS` instead of the directories above when it is set.

## What is found

- The file of a theme's directory that matches the size and the scale exactly; else the nearest one. A raster picture
  that is smaller than the size comes after every other candidate. At scale 2 an SVG of the directory is taken first.
- The themes that the theme inherits, in order, then `hicolor`, then the files directly in the base directories, then
  `pixmaps`.
- SVG and PNG files only. No XPM, no `.svgz`.

## Changes and cost

The lookup keeps its answers. Installed icons are seen when a binding that calls `find` is evaluated again: the
directories are checked at the first call that is at least five seconds after the last check, and not before. A binding
that is not evaluated again keeps its answer. There is no timer and no watch of the directories.

## Not done

- XPM files, and symbolic icons are not recolored.
- A name is not shortened at its dashes (`org.example.App` is not tried as `App`).
- A theme set only with `gsettings` is not read.
