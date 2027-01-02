# Findings of the drafts (#357)

Written from `kachel doc`, `check` and `inspect` alone. Weight: high, medium, low.

## 1. Two surfaces that animate one value are not in step (missing, high)
The obvious attached panel, where the bar leaves a gap in its line and the panel draws its own frame, tears while it moves: in 11 of 37
grabs on a nested niri, by up to 15 px. The guides read for the drafts do not warn of it.

    -- as it is: both glide, on two surfaces
    shell.bar(..., Row { paint = [Shader(line_with_gap, {x = x ~ Smooth})] })
    Panel { margin = ..., paint = [Border(1px, line)] }
    -- as it should be: an attached panel that Kachel draws with its bar
    Panel { attached = true, ... }

Way around, used by all three drafts: one surface below the bar, as wide as the output and always open, draws the bar's line and the frame as
one contour. The guide `surfaces` should show it at least.

## 2. A panel has no place along the bar (missing, high)
`Panel` has nine positions and one `margin`, but no offset and no anchor to an element, so a panel under its module needs the wide surface of
finding 1. Its clear part then takes the clicks of the desktop while a panel is open.

    -- as it is
    Panel { position = TopLeft, width = px(output_width), click_through = not open, Box { x = px(place), ... } }
    -- as it should be
    Panel { below = #net, ... }

## 3. `x` and `y` of a panel's first element do nothing, silently (documentation gap or bug, medium)
A box with `y = 9px` directly in a `Panel` sits at 0, and what sticks out above it is cut. `check` says nothing.

    Panel { Box { y = 9px, ... } }          -- y is ignored
    Panel { Box { Box { y = 9px, ... } } }  -- the way around

## 4. Nothing clips a box (missing, medium)
Only `Scroll` clips, so content shows outside of a frame that is still growing. The drafts delay their content instead.

    -- as it should be
    Box { height = h ~ Smooth, clip = true, ... }

## 5. Text that types or decodes itself needs a counter of its own (missing, medium)
Each place needs a state, a run number and a chain of `time.after`, and every text an offset into it: about 40 lines in `common/model.kl`.

    -- as it should be: a number that glides and can be read by an expression
    Text { text = typed(name, count ~ Linear(400ms)) }

## 6. The cursor of a `TextField` is a line of 1 px (missing, medium)
No block, no width, no motion. The drafts hide it and draw their own from the length of the text times the width of a character, which is right
only for a monospaced font and only with the cursor at the end.

    TextField { cursor = Block, ... }       -- as it should be

## 7. The width of a text cannot be read (missing, medium)
The gap for a title in a frame needs it, so the width of a character is a constant per font and size in each draft.

## 8. Guides send the reader to `examples/bar` (documentation gap, medium)
`surfaces`, `motion`, `inspector` and `tools` do, and who has only the binary has no examples.

## 9. The bundled font is not monospaced (missing, low)
A shell in the manner of a terminal has to bring its own font in `fonts/`.

## 10. `kachel fmt` takes one path (tooling, low)
`kachel fmt *.kl` is E0024; a directory works.

## 11. `--inspect-socket` hides a shell from `kachel call` (tooling, low)
A shell run with its own socket is found only with `--socket`. The message E0011 tells the reader to start a shell with `--headless`, though one
is running.
