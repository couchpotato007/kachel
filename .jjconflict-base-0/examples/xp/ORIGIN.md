# Origin of the graphics and fonts of `examples/xp`

- `emblem.svg`: made for this project (an orange glazed tile with a star). Not a flag, not a logo of any company.
- `icons/*.svg`: six 32 px icons made for this project (`browser` a globe, `terminal` a window with a prompt, `files` a
  folder, `editor` a page with a pencil, `music` a note, `window` the default: an empty window). Their gradients and
  outlines are drawn here. No logo of any product.
- The shaders are Kachel functions written for this project: `start_shape` in `taskbar.kl` (the gradient and the rounded
  right corners of the start button) and `unfold` in `menu.kl` (the menu's opening and closing).
- The taskbar's gradients and borders are paint of `taskbar.kl`: colours chosen for this project, no picture file.
- The font: none is named, so the bundled font draws every text: DejaVu Sans, from `crates/kachel-render/fonts/`,
  with its licence there.

No file of this example is taken from Microsoft or from any other Windows theme.
