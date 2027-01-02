# Palette files

The themes of the shell are in `theme/palettes.kl`. A palette file gives the colors of the shell instead: choose it on the
themes page (the field under the rows, or `kachel call theme palette PATH`), and the shell follows it from then on. An empty
path takes it away and the table's theme comes back. `kachel call theme palette ""` does the same.

The file is a JSON object. It needs these keys, each a color as `#rrggbb` or `#rrggbbaa`:

- `color0` to `color15`: the 16 terminal colors;
- `background`: the ground of the shell;
- `foreground`: the text.

`accent` is optional: the accent of the shell. Without it the accent is `color4`, unless the user picked another slot on the
themes page (`kachel call theme accent N`, from 0 to 15), which then wins.

```json
{
  "background": "#1b1d2b", "foreground": "#d9e0ee",
  "color0": "#1b1d2b", "color1": "#e27878", "color2": "#b4be82", "color3": "#e2a478", "color4": "#84a0c6",
  "color5": "#a093c7", "color6": "#89b8c2", "color7": "#c6c8d1", "color8": "#6b7089", "color9": "#e98a8a",
  "color10": "#c0ca92", "color11": "#e8b58a", "color12": "#9cb4d8", "color13": "#b3a4d6", "color14": "#a0c8d2",
  "color15": "#d9e0ee"
}
```

- A change of the file is followed while the shell runs.
- A file that is broken or missing is told on the themes page with its reason, and the last good colors stay. A file that
  is good again clears the message.
- The colors of the shell are made from `background`, `foreground` and the accent, by `theme.colors_of` (`theme/colors.kl`):
  text, dim text, accent and line are moved away from the ground where they do not read (contrast 4.5, 3, 4.5 and 1.5).
- The color file for niri is written in the state directory of the shell (`prompt/niri-colors.kdl`) whenever the colors change.
  The themes page shows the line that the niri configuration needs to include it.
