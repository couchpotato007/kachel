# Surfaces

Bars on the outputs of a shell, and the `--headless` mode that renders them offscreen.

## Shells: `shell.bar` and `--headless`

`import "kachel/shell"` opens surfaces (SPEC 10.6, ADR 0030). `Anchor` is a prelude enum: `Top` or `Bottom`.
- An open surface keeps the run alive; a finite run needs `--fake time=FILE` with `until`. Without a Wayland display
  `shell.bar` gives `E0016` and no bar, and the run exits with code 1.
- `kachel run DIR` shows the bars on `$WAYLAND_DISPLAY` (layer-shell, ADR 0032); a click runs its `on_click`. The
  bar is drawn on a GPU surface of the same display (ADR 0063).
  `kachel run --headless [--snapshot DIR]` renders offscreen: without niri there is one output, `HEADLESS-1`, 1920 by
  1080, and `--snapshot DIR` writes `bar-OUTPUT.png` and `.json` at the end (`background-OUTPUT` for a background).
- A bar without a `paint` is see-through on Wayland, where nothing is drawn under it, and black in a headless picture.
  A bar that paints a translucent fill shows what is behind it on Wayland, such as a background.
- A bar outside the devshell needs the `kachel` package: `nix build .#kachel`, then `result/bin/kachel run DIR`. Without
  libwayland or libvulkan the run stops with `E0030` (ADR 0065). On a display kachel loads only the Vulkan drivers of the
  machine's GPU unless a `VK_*` driver variable is set (ADR 0066).
- A surface is rendered only when a binding in its tree changed or it opens: an idle shell renders nothing.

## Moving a bar: `shell.move_bar`

`shell.move_bar({output = o, from = Top, to = Bottom})` (ADR 0120) moves the bars of `o` that are anchored to `from` to the
other edge, in place: the bar keeps its surface, its tree, its `state`s, its hover and its open popups and panels. The panels
of the output are placed again in the free area that the bar leaves. Nothing happens for `from` equal to `to` or for an output
without such a bar; an unknown output gives W0007. Call it in a handler, such as `on_click`, not in a binding (E0510). A settings
window that moves the bar calls it for each output; a bar that `shell.bar` opened later keeps the anchor it was opened with.

## Reacting to a change: `shell.on_change`

An element shows a changed value by itself. When something is to be *done* at a change (write a file, call an action, set a
`state`), use `shell.on_change(read, f)` (ADR 0098): `read` is watched like a binding, and `f` runs as a handler with each new value.

```kachel check
import "kachel/niri"
import "kachel/shell"
import "std/array"

pub fn main()
  shell.on_change(fn() array.map(niri.monitors, fn(m) m.name end) end, fn(names) print(names) end)
end
```

- `f` is not called for the value at the start, and not when `read` gives an equal value again. Several changes in one turn of the
  loop are one call, with the last value.
- It lasts until the program ends, so call it in `main`; a component that calls it adds another one for each instance.
- An `f` that changes what `read` reads is called again, so it has to come to rest.

## Backgrounds

`shell.background({output = o.name}, Root {})` opens a surface that covers its output, behind the windows and the bars
(ADR 0091). It is opened like a bar: `shell.each_output` closes it with its output, and an unknown output (W0007) or a second
background of an output (W0020) gives a warning and no surface. Its root is any element, and it is checked like one:

```
component Wallpaper()
  Column { paint = [Fill(#203040ff)] }
end

pub fn main()
  shell.each_output(fn(o) shell.background({output = o.name}, Wallpaper {}) end)
end
```

- It reserves no space and takes no keyboard. Its elements take the pointer and hovers like a bar's, and its popups are
  behind the windows too, while its panels stay above them.
- It is one surface of the output, so an output has one background. Put several pictures or shaders in one root.
- It draws nothing while it is idle, like a bar. Another program may show the wallpaper instead: nothing else depends on it.
- Run one of the two: another wallpaper program has a surface on the same layer, and the one that opens last hides the other.
- On niri the overview draws its own backdrop over the windows. To keep the background in the overview, place it within
  the backdrop with a layer rule:

```
layer-rule {
  match namespace="^kachel-background$"
  place-within-backdrop true
}
```

## Hover

`on_hover` is a prop of every element (`Text`, `Row`, `Column`, `Box`): a function `fn(h) -> ()` that is called
with `true` when the pointer enters the node and with `false` when it leaves (#117). Use it for tooltips and for effects
the `hover` block (`kachel doc guide styles`) cannot express.

```kachel check
component Tip()
  state hot = false
  Row {
    padding = 4px, on_hover = fn(h) hot = h end,
    Text { text = if hot then "over the row" else "" end },
  }
end
```

- Order: when the pointer moves, the nodes it left are called with `false`, deepest first, and then the nodes it entered
  are called with `true`, from the root down. A node the pointer stays over is not called. A node that is leaving gets no
  call. The same holds for a node that is removed while the pointer is over it, so no `on_hover(false)` comes for it: keep
  such state in the removed component itself, not in a variable the program reads elsewhere (#182).
- There is no readable hovered signal: a handler cannot ask whether the pointer is over its node. It sees the changes, so
  it writes its own state from them.
- A panic in a handler is reported and undoes its state writes, as a click does. The other calls of the same move still
  run, and the first error goes back to the client.
- The headless inspector's `pointer` and the pointer of a Wayland bar fire the same handlers in the same order.

## Dragging

`on_drag` is a prop of every element: a function that follows the pointer while the left button is held (ADR 0096). It gets
`{phase, dx, dy, x, y}`: the phase, the way since the press, and where in the element the press was.

```kachel check
component Knob()
  state at = 0px
  state start = 0px
  Box {
    id = "knob", width = 20px, height = 20px, translate_x = at,
    on_drag = fn(d)
      if d.phase == DragStart then start = at end
      at = if d.phase == DragCancel then start else start + d.dx end
    end,
  }
end
```

- `DragStart` comes once the pointer is 4 px away from the press, then `DragMove`, and `DragEnd` when the button is released.
  `DragCancel` comes when the pointer or the surface is lost. Below 4 px the press is a click; a drag never clicks.
- The nearest element with an `on_drag` under the press gets the whole drag, also outside of it and of the surface. The way
  stays right while the element moves.
- An element that is gone gets no call, so keep the state of a drag in its component.
- While a handler is busy, waiting moves are joined into the newest one. Limits and snapping are program code.
- The inspector drives a drag with `pointer`: `down`, `move`, `up`. `record do=pointer` shows what one step moves.

## Other buttons and the wheel

`on_right_click` and `on_middle_click` are props of the elements that take `on_click`; `on_wheel` is a prop of every element
except `Scroll` and `TextField` (ADR 0109). A right or middle click is a click of its button: the press and the release must
be on the same element, and the nearest ancestor with the prop runs. It takes no focus, no pressed look and no drag, and a
left drag that runs goes on. `on_wheel` gets the way of the wheel in px, `{dx, dy}`, positive towards the end. A `Scroll`
on the way up takes the wheel while it can move; otherwise the nearest element with `on_wheel` gets it.

```kachel check
component Volume()
  state level = 50
  Box {
    id = "volume", width = 120px, height = 20px,
    on_wheel = fn(w)
      if w.dy < 0px then level = level + 5 else level = level - 5 end
    end,
    on_right_click = fn() level = 50 end,
    Text { text = "volume {level}" },
  }
end
```

- While a handler is busy, the waiting wheels of one element are added up into one, as the moves of a drag are joined.
- The inspector sends them with `pointer button=right|middle` and `click button=right`, and `scroll` sends a wheel.

## While a handler is busy

- Handlers run one at a time, in the order of the events.
- While one runs, motion, hover, press and focus looks go on: a panel's animation, the hover fade of a button.
- Clicks and keys made meanwhile wait and run after it, with the handler and the values the element has then.
- An event for an element that is gone is dropped, also when an equal element came back.
- A panic undoes the writes of its handler; the waiting events still run.
- A hot reload waits for the handler, keeps `state`, and drops the events that still wait.
- Headless runs take turns on one thread, so their runs repeat exactly.

## Keyboard

`on_key` is a prop of every element (`Text`, `Row`, `Column`, `Box`): a function `fn(k) -> bool` that returns
`true` when it handled the key (ADR 0071). The record `k` has `name`, the xkb keysym name (`Escape`, `Down`, `a`), `text`,
what the key produces, and the flags `ctrl`, `alt`, `shift` and `super` (the logo key).

```kachel check
component Panel()
  state open = true
  Column {
    padding = 8px,
    on_key = fn(k)
      if k.name == "Escape" and open then
        open = false
        true
      else
        false
      end
    end,
    Text { text = "close", on_click = fn() open = false end },
  }
end
```

- Focus: a click sets the focused node to its nearest ancestor-or-self that has `on_key` or that Tab reaches, or to the
  surface root when there is none. A key starts at the focused node and bubbles up through its ancestors, and each
  `on_key` on the way is called until one returns `true`. With nothing focused a key starts at the surface's root element.
- A panic in a handler stops the bubble and undoes its state writes, as a click does. A leaving node gets no key.
- There is no IME. A focused `TextField` takes the keys it edits before any `on_key` (see Text fields). Tab moves the focus
  (see Focus below), and the arrows, Page Up and Down, Home and End scroll a `Scroll` (see Scrolling). `kachel inspect key`
  sends a key headless (see the inspector guide).
- Keys on Wayland need keyboard focus, which the compositor gives (#116, ADR 0032 amendment). A bar never has it, so its
  `on_key` gets no keys there. A panel has it by its `keyboard` mode: `Exclusive` at once while open, `OnDemand` after a
  click into it, `Never` not at all. A popup has no keyboard focus of its own: a key of its parent goes to the popup that
  grabs (see Popups), so a menu that takes keys sits in a panel with `keyboard` `OnDemand` or `Exclusive`, not in a bar. The
  focused surface gets the keys as the keyboard sends them: the layout of the user's keymap. A held key repeats at the
  compositor's rate (#251); a repeat reaches `on_key` and moves Tab, but neither clicks nor dismisses.

## Focus

Tab and Shift+Tab move the focus from one element to the next or the previous one of the surface, in the order of the tree,
and wrap around. When the focused element is gone, they go on from its place. They stop at every element with `on_click` and at every `TextField`; `focusable = false` takes one out, and
`focusable = true` puts one without `on_click` in. A key goes to the `on_key` handlers first. When none takes it, Tab moves the focus, and Enter or
Space clicks the focused element when it has `on_click`. The block `focused = { ... }` gives the look while the focus is shown: it is shown
after Tab, Enter or Space, and a press with the pointer hides it.

```kachel check
component Form()
  state picked = ""
  Column {
    Text { text = "first", on_click = fn() picked = "first" end },
    Text { text = "second", focusable = true, focused = { color = #ffffff } },
    Text { text = "not a stop", on_click = fn() picked = "x" end, focusable = false },
  }
end
```

## Text fields

A `TextField` is one line of text that the user edits. The text belongs to the program: `text` is what it shows, and each
edit comes out through `on_change` as the whole new text, so the program keeps it, limits it or sets it again. The cursor
and the offset of the text are kept by the render side (ADR 0101, #254).

```kachel check
component Search()
  state query = ""
  state submitted = ""
  Column {
    padding = 8px, gap = 8px,
    TextField {
      id = "search", text = query, placeholder = "Search", width = 200px, autofocus = true,
      on_change = fn(t) query = t end,
      on_submit = fn(t) submitted = t end,
    },
    Text { text = "submitted: {submitted}" },
  }
end
```

- The keys a focused field takes come before any `on_key`, its own too: text (without Ctrl, Alt or Super), BackSpace and
  Delete, Left and Right, Home and End; with Ctrl, BackSpace, Delete, Left and Right work by word. Return goes to `on_submit`
  when there is one. The others bubble as for any element: Escape, Up, Down, Page Up and Down, Tab, a Return without
  `on_submit`, keys with Alt or Super, and unknown Ctrl keys. So the Escape of a window still closes it.
- Each edit is shown at once and answered by `on_change`; the keys that follow wait for the answer, so no edit is lost. When the
  program sets another text, the field shows it. The cursor stays before the text that stood behind it when the new text still
  ends with that; else it keeps its place, or goes to the end of a shorter text.
- A press on a field focuses it and puts the cursor at the nearest place in the text. It never clicks the element above it. Tab
  moves the focus into a field with the cursor at the end, and a field is a stop of Tab unless `focusable = false`.
- `autofocus = true` gives the focus to a field that appears new in the shown tree, with the cursor at the end. A hot reload
  that keeps the field does not count as new. Of several new fields, the first in tree order gets it.
- `placeholder` shows while the text is empty, in `placeholder_color` (default: `color` at half its alpha). `cursor_color` is the
  colour of the cursor (default: `color`). The cursor is a 1 px line; it does not blink, and it shows only while the field has
  the focus. `focused = { ... }` gives the look while the focus shows, as for other elements.
- `secret = true` hides the text (ADR 0119): the field shows one dot for each character, and the caret and the selection are
  placed among the dots. A word move covers the whole text. Ctrl+C and Ctrl+X do nothing in it; a paste still works. `on_change`
  still gets the text, since the program owns it. The inspector shows the dots, and
  `<secret text>` wherever else an answer would hold the text. The limits:
  - With `secret = false`, as a button "show password" sets it, the text is shown and copied as in any field.
  - The text is hidden while a secret field holds it. When the field is gone or empty, a state, a log line or a fake log that
    still has the text shows it. So empty the state as soon as the text is used, and never `print` the text.
  - A changed text (reversed, encoded, split) is not recognised, and of a text under 4 characters only an equal one is.
  - The answer of `call` is what the program returns; it is not changed. The output of the program is not changed either.
  - A `Text` that shows the secret has it on the screen and in a picture. The number of characters is always visible.
  - The bar's password line of a new network (`examples/bar/control.kl`, #303) is an example: one state holds the password while
    the line is open, and it is emptied when the join gets it, at Cancel, at Escape, and when the page or the panel closes.
- A field is one line of its font plus its padding, also in a column that is too low for it (a `height` or `min_height`
  of its own changes that). It is 200 px wide when nothing else gives a width (`width`, or `align_self = Stretch` in a
  column). A longer text is cut at the padding, with no ellipsis; the field moves the text so that the cursor stays in
  view.
- Dead keys are composed by xkb; the compose table depends on the locale of the process.
- A field in a bar gets no keys on Wayland, as an `on_key` in a bar does not (see Keyboard above).
- Selection: Shift with Left, Right, Home or End selects, Ctrl+A selects the whole text, a drag with the mouse selects,
  and a double click selects a word (a press on a space selects the space). Left and Right without Shift go to the start
  or the end of a selection. Typing, a paste, BackSpace and Delete replace or remove the selection. The selection is
  drawn in `selection_color` (default: `color` at 30 % of its alpha), and only while the field has the focus.
- Clipboard: Ctrl+C copies the selection, Ctrl+X cuts it, Ctrl+V pastes at the cursor. The field takes these keys before
  any `on_key`, also with nothing selected. On a display the clipboard is the user's, through Wayland. A pasted text
  becomes one line: line breaks and tabs become spaces, and it ends after 10,000 characters. A paste takes a moment, and the keys of its window wait for it.
  A paste is one change for `on_change`.
- The inspector types a text into the focused field (the inspector guide). It reads and sets the clipboard of a headless
  run.

## Scrolling

`Scroll` shows a part of its children along one axis: vertical by default, or a row with `horizontal = true`. Its
children lie along the axis as in a `Column` (or a `Row`), and they do not shrink along it. Bound its size with a
`height` or `max_height` (or a `width`): without a bound it is as long as its content. What lies outside its box is cut
off and takes no pointer input.

```kachel check
component Feed({items = ["a", "b", "c", "d", "e", "f"]})
  Scroll { max_height = 120px, padding = 8px, gap = 4px, paint = [Fill(#1e293bff)],
    for item in items key item do
      Text { text = item },
    end,
  }
end
```

- The wheel and the touchpad move it. One notch of the wheel is 48 px; a touchpad moves by its own pixels.
- A wheel event goes to the innermost `Scroll` under the pointer that can still move in that direction. When it is at
  its end, the next `Scroll` outside takes the event. A vertical wheel (`dy`) moves a vertical `Scroll`; a horizontal
  `Scroll` takes `dy` only where no vertical one is under the pointer, and a horizontal wheel (`dx`) moves a horizontal
  one.
- The offset is kept by the render side, not by the program: the program cannot read it. It moves while a handler is
  busy, and a hot reload keeps it. A `Scroll` that leaves keeps its offset until it is gone; one that comes back later
  starts at 0.
- A click needs its release inside the visible part of every `Scroll` above the node.
- The inspector moves it with `scroll` (the inspector guide), and the scene node of a `Scroll` carries `scroll`.

The bar is the thumb of the content, drawn at the end edge of the box (the bottom edge of a horizontal one), 2 px in from
its edges. It shows only when the content is longer than the box. `bar_width` is its width (default 4px), and
`bar_color` its colour (default: the inherited `color` at 40 % of its alpha). `bar_width = 0px` hides it. Both glide
with `~` and may stand in blocks, such as `hover`. The thumb is at least 24 px long.

```kachel check
component Thumbs()
  Scroll { max_height = 120px, bar_width = 6px, bar_color = #38bdf8ff, paint = [Fill(#1e293bff)],
    hover = { bar_width = 10px },
    for item in ["a", "b", "c", "d", "e", "f"] key item do
      Text { text = item },
    end,
  }
end
```

- A press on the thumb drags the bar: the offset follows the pointer, also outside the surface, until the release. That
  press clicks nothing, calls no `on_drag` and keeps the focus. A press beside the thumb goes to the content as before.
  A thumb that a sibling covers, or that an outer `Scroll` cuts off, takes no press.
- The keys scroll when no `on_key` takes them and no Ctrl, Alt, Super or Shift is down. The arrows move 48 px along
  their axis (Up and Down a vertical `Scroll`, Left and Right a horizontal one), Page Up and Page Down 90 % of the
  visible part, and Home and End go to the ends. A repeat scrolls too. The `Scroll` that takes a key is the innermost one
  above the focus that can still move that way; without a focus, or with a focus in no `Scroll`, the first one in tree
  order that can. A leaving `Scroll` takes no key.
- A key that an `on_key` is in the way of waits for its answer, as Tab does: it scrolls when the handler does not take
  it. A handler that takes the key, or panics, leaves the place as it is.
- A focus that Tab moves is scrolled into view: each `Scroll` above it moves by the least way that shows the whole
  element, innermost first. An element longer than the visible part is shown from its start. A click does not scroll.
- `in_view = true` does the same for an element that is new as such: it was not `in_view` in the frame before, it did not
  exist, or its place in the content of its innermost `Scroll` or its size changed. The focus stays where it is, so a
  launcher can keep the focus in its text field and move the chosen entry with the arrows. A `Scroll` that the user moved
  by hand is not pulled back by a frame in which the element does not change its place. Without a `Scroll` above it, it
  scrolls nothing.

```kachel check
component Choices()
  state chosen = 0
  Scroll { max_height = 120px, paint = [Fill(#1e293bff)],
    for i in range(0, 6) key i do
      Text { text = "item {i}", in_view = chosen == i },
    end,
  }
end
```

## Popups

`Popup { ... }` (#118, ADR 0072) shows its children as a surface of its own, next to its parent element. It takes no room
in its parent's flow, and its own surface gets the input of the popup, not the bar's.

- Props, with their defaults: `placement` is `Below` (`Below`, `Above`, `Left`, `Right`), `align` is `Center` (`Start`,
  `Center`, `End`), `offset` is `0px` (the gap between the anchor and the popup, on the placement's axis), `on_dismiss`
  (below), and `on_hover`, `on_drag`, `on_key`, the padding, sizes, `radius`, `paint`, text values and modifiers of the other elements.
  `width` and `height` win over the size of the content. The children stack as in a `Box`.
- The anchor is the nearest ancestor that is not a component. A `Text` has no children, so to attach a popup to a
  text, wrap both in a `Box`.
- The size is the content at its largest (max-content). A popup that would leave its output flips to the opposite side of
  its anchor, then slides along the other axis to stay inside (the rules of `xdg_positioner`).
- A `Popup` inside the content of another popup is parented to it. Each popup is named `popup-N`, counted from 1 per run.

```kachel check
component Info()
  state hot = false
  Box {
    on_hover = fn(h) hot = h end,
    Text { text = "info" },
    if hot then
      Popup { placement = Right, offset = 4px,
        Text { text = "a tooltip", padding = 4px },
      },
    end,
  }
end
```

A popup with `on_dismiss` is a menu: it grabs. A click or a pointer press on another surface, or an unhandled `Escape` on
the popup itself, calls `on_dismiss` once and makes the press consumed: the element under it gets no hover, press or
`on_click`. A popup without `on_dismiss` (a tooltip) never grabs and is never dismissed by a click.

```kachel check
component Menu()
  state open = false
  Box {
    Text { text = "menu", on_click = fn() open = not open end },
    if open then
      Popup { placement = Below, on_dismiss = fn() open = false end,
        Text { text = "menu", padding = 8px, paint = [Fill(#334155)] },
      },
    end,
  }
end
```

- Nested menus: a click on the outer menu dismisses only the inner one. A click on the bar dismisses both, the inner first:
  a popup's children are dismissed before it.
- In the inspector each popup is a surface named `popup-N`, with `kind` `popup`, the name of its `parent`, its `position`
  in the parent's coordinates and `grab` (`true` only with `on_dismiss`). The `click`, `pointer` and `key` replies carry
  `dismissed` (the names, in call order) when a popup was dismissed. The inspector guide has the methods.
- On Wayland (#119) a popup is an `xdg_popup` of the bar or panel it is in, placed by an `xdg_positioner`: below its
  anchor, flipped above (or to the side) when it would leave the output, and slid along the edge. The gap is kept on both
  sides of the flip. The position the compositor chose is the one the inspector reports; the headless backend computes the
  same rules itself.
- A grab needs an input serial. A popup with `on_dismiss` takes the grab with the serial of the last click or key press of
  its surface, so the popup must be opened by an input that was there. A popup opened from a timer, before any press, has no
  grab: it is shown, and no outside click dismisses it.
- An outside click on another client's surface dismisses a grabbing popup, as the compositor reports it: its `on_dismiss`
  runs as a press outside does. A press on the bar outside the popup dismisses it too, and that press is consumed.
- The keys of a grabbing popup: sway gives no keyboard focus to a popup of a layer surface, so the backend's keys of a
  surface go to its most recently opened grabbing popup (its `on_key` first, then Escape dismisses it). niri gives the
  popup the keys itself (seen in #289, nested). The inspector's
  `key` names its surface and is not routed.
- A popup on a compositor without `xdg_wm_base` is refused with W0014, and the run goes on without it. The headless backend
  shows popups in full.
- A popup's `effect` with a `margin` grows its surface on each side (ADR 0083, point 9; the guide `styles.md`, "Effects on a
  popup"). Its content stays where it is, and a press in the margin is a press outside the popup, on Wayland and headless.

## Panels

`Panel { ... }` (#120, ADR 0073) shows its children as a surface of its own: on Wayland a layer-shell surface on the output
of the surface that holds it, over the bars. It is open while it is rendered, so `if open then Panel { ... } end` opens it
and removing it closes it. A `Panel` takes no room in its parent's flow, like a popup.

- Props, with their defaults: `position` is `TopCenter`, one of the nine places of the prelude enum `Position` (`TopLeft`,
  `TopCenter`, `TopRight`, `MiddleLeft`, `Middle`, `MiddleRight`, `BottomLeft`, `BottomCenter`, `BottomRight`). `margin` is
  `0px`, the gap to the edges the panel sits on. `keyboard` is `OnDemand`, the prelude enum `Keyboard`: `Never`, `OnDemand`
  (the panel takes the keyboard when it is clicked) or `Exclusive` (always, while open). `exclusive_zone` is `0px`: the
  space the panel reserves at its edge, none by default, so no window is moved. A negative zone (`-1px`) reserves nothing and
  ignores the zones of the others: the panel is placed in the whole output, over the bars and the panels that reserve room,
  and `margin` counts from the edge of the output. `click_through` is `false`: `true` lets the
  pointer pass the panel to what lies below it (ADR 0114). The surface of such a panel takes no pointer input (on Wayland an
  empty input region, committed with the surface), so a click, a press, a drag, a hover or a wheel at a point of it reaches
  the window below, and headless no node of the panel is hit; the prop may change while the panel is open. It is for an
  overlay that shows and takes no input, such as the sample bar's OSD (`examples/bar/osd.kl`). `width` and `height` set the size; without
  them the panel is as large as its content (max-content), and at least 1 x 1 px: an empty panel is never a 0 x 0 surface. `on_dismiss` (`fn()`, optional) runs once when the panel is
  dismissed: a press on another surface of the shell, an `Escape` that no `on_key` handled, or the keyboard focus leaving
  the panel for a surface that is not the panel or one of its descendants (#125, ADR 0073). A panel without it stays open
  until its `if` closes it. `on_hover`, `on_drag`, `on_key`, the padding, sizes,
  `radius`, `paint`, `effect`, text values and modifiers are the props of the other elements; the children stack as in a
  `Box`. A panel's `effect` covers its whole box, and its `exiting` effect keeps the surface open until it has run (#181).
- Per output: a panel belongs to the surface that holds it. A shell with one bar per output gets one panel per output,
  each on its own output.
- Headless the panel is placed by the rules of `position` and `margin` in the part of its output that the bars leave free
  (a bar's height at its edge, and the zone of a panel at a centred edge or side, ADR 0073 "Changed in #181"); on Wayland
  the compositor places the layer surface with the same anchors and the same free area. A changed position, size,
  margin, zone or keyboard mode moves the panel in place on Wayland, and headless too: it keeps its surface name, its hover
  and its drag (#269). The input region of a `click_through` panel changes in place in the same way.
- Keyboard: the mode is set on the layer surface. Keys reach a panel on Wayland once the keyboard focus is delivered (#116);
  headless, `kachel inspect key` sends them as for a bar. On Wayland the keyboard enter and leave tell the shell which
  surface has the focus (#125), which is how `on_dismiss` sees a focus loss.
- Lifecycle: `starting` runs when the panel opens, and a removed panel keeps its surface until its `exiting` block has
  settled.
- The surface is as large as the panel and cuts off what is painted outside it. For a shadow or a slide, give the panel a
  clear padding and put the card with the background and the shadow inside it, as `examples/bar/calendar.kl` does.
- A `Popup` inside a panel is a surface of the panel (`popup-N`, parented to it).
- Each panel is named `panel-N`, counted from 1 per run. Its scene has `kind` `panel`, `parent`, `output`, `position` (the
  top left corner on its output), `keyboard`, `exclusive_zone` and `click_through`.

```kachel check
component Calendar()
  state open = false
  Row {
    Text { text = "calendar", on_click = fn() open = not open end },
    if open then
      Panel { position = TopRight, margin = 8px, keyboard = OnDemand,
        on_dismiss = fn() open = false end,
        padding = 12px, radius = 8px, paint = [Fill(#334155)], opacity = 1.0 ~ Ease(200ms),
        starting = { opacity = 0.0 }, exiting = { opacity = 0.0 },
        Text { text = "calendar" },
      },
    end,
  }
end
```

The text opens the panel at the top right. Escape closes it, and so does a press on the text or on any other surface of
the shell, or the keyboard focus leaving the panel (`on_dismiss`, #125). The sample shell's calendar
(`examples/bar/calendar.kl`) is the same kind of panel: a grid of the month, closed the same way.

## Windows

`Window { ... }` (ADR 0099) shows its children in an ordinary window, which the compositor places, moves and resizes like that
of any other program. It is open while it is rendered, as a panel is, and several can be open. A window below a bar closes with
its bar. Use a panel for what belongs to the bar, and a window for what the user works in for a while.

```kachel check
component Notes()
  state open = false
  Row {
    Text { text = "notes", on_click = fn() open = true end },
    if open then
      Window { title = "Notes", app_id = "my-shell.notes", width = 480px, height = 320px, min_width = 240px,
        padding = 12px, paint = [Fill(#1e293b)],
        on_close = fn() open = false end,
        Text { text = "close me like any window" },
      },
    end,
  }
end
```

A window that is not part of a bar goes into `main` with `shell.window`. Its element has no surface of its own and belongs to no
output: a package `state` opens and closes the windows that it renders, and any bar can change that state.

```kachel check
import "kachel/shell"

state open = false

component Bar({output})
  Row { Text { text = "settings", on_click = fn() open = true end } }
end

component Windows()
  Column {
    if open then
      Window { title = "Settings", width = 480px, height = 320px, on_close = fn() open = false end,
        Text { text = "one window, whichever bar opened it" },
      },
    end,
  }
end

pub fn main()
  shell.window(Windows {})
  shell.each_output(fn(o) shell.bar({output = o.name, anchor = Top, height = 30px}, Bar { output = o.name }) end)
end
```

| | `Window` in a bar | `Window` in `shell.window` |
|---|---|---|
| The state that opens it | the component's own | a package `state` |
| A click on each of two bars | opens two windows | opens one |
| The output goes away | the window closes with the bar | the window stays, also without any output |

What `shell.window` renders outside a `Window` is not shown, and neither is a popup there or a panel in one of its windows (W0014).
The element keeps the run going as a bar does, also while no window is open. Call it in `main`: in `each_output` its windows would
close with the output.

- A hot reload keeps an open window: its surface, its size, its name and its state. The new program's window with the same `app_id`
  takes it over, the one at the same place in the tree first. A window that the new program does not render closes.
- `on_close` (`fn()`) is required (E0305): it runs when the compositor asks the window to close (its key, a close button), and
  nothing else happens. The window goes when the program no longer renders it, so a handler that changes no state keeps it open.
- `title` is what the compositor shows (empty by default), `app_id` what its window rules match (`kachel` by default). A change of
  one of them, or of the smallest size, reaches the open window.
- `width` and `height` are its **first** size, read when it opens; without one the window is as large as its content. After that
  the compositor decides, and the children are laid out in the size it gives: use `grow` and `align_self = Stretch` on them.
  `min_width` and `min_height` are the smallest size asked of the compositor, which may still give a smaller one.
- The other props are those of a `Panel` without `position`, `margin`, `keyboard`, `exclusive_zone`, `click_through`, `on_dismiss`,
  `max_width` and `max_height`. The children stack as in a `Box`. A window without a `paint` is see-through.
- A window is never dismissed: a press outside does nothing to it, and neither does Escape, unless an `on_key` handles it.
- A `Popup` in a window works as in a bar. Kachel draws no title bar, and there are no modal windows.
- A window is part of the shell's program: a panic in a handler is undone and reported as everywhere, but a handler that never
  returns stops the bar too.
- Each window is named `window-N`, counted from 1 per run. Its scene has `kind` `window`, `parent`, `output`, `title`, `app_id`
  and `min_size`; the parent of a window of `shell.window` is its element, `host-N` with `kind` `host`, and its `output` is null. It
  has no position, which a compositor tells nobody. The inspector's `window` asks it to close and resizes it.
- On Wayland it is an `xdg_toplevel`. niri and sway tile it like any window: to have it float at its first size, match its app id in a
  window rule (niri: `window-rule { match app-id="^my-shell.notes$"; open-floating true }`).

The sample shell `examples/bar` (a bar per output with workspaces and a clock) is the reference for a shell project;
`kachel check examples/bar` is clean.
The taskbar `examples/xp` (a bar per output at the bottom edge, with a start button, the windows and a clock) is a second
reference; `kachel check examples/xp` is clean.

The paper shell `examples/paper` (a strip of paper per output, a calendar and a window list as notes) is the reference for
shaders written in Kachel: the notes are popups whose effect has a `margin`, unfold with `starting` and tear with `exiting`.
Reference: `kachel doc kachel/shell`.

## What follows its state

A component is an element with its own `state`. What it shows follows what it reads, and so does control flow that is
written where an element is (ADR 0108):

- An `if` or `match` child is a region: the branch taken follows the values it reads.
- A call of a function that returns an element is a region as well, as a child or as the body of a component. It is made
  again when one of its arguments changes; the arguments that are elements or function literals are not compared. The
  components in it keep their state while their arguments are equal.
- The body of a component that is an `if` or `match` is a region, and so is the last expression of each of its branches.
- Still made once: an element bound with `let`, and a plain `let` of a prop or of state: its value is read when the
  component is made. Read the prop in the `if` instead, as in the example, or bind a `derived` value, which follows
  what it reads.

```lua
fn face(i: Item): Element
  Text { text = "face {i.title}" }
end

component Badge({n}: {n: Item})
  if n.title == "old" then Text { text = "old" } else Text { text = "new" } end
end

component Bar()
  Row { face(one), Badge { n = one } }
end
```
