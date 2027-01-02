# Findings

What Kachel lacked, or made hard, while `prompt` was written from its documentation alone (ADR 0123). One entry per finding, in the order
they were met; a number is never used again. An entry that is met once more gets a line "Again:" with the place, not a second entry.

- **Kind:** `bug` (it does not do what its documentation says), `missing`, `awkward` (it works, but is hard to write or to read), `docs` (a gap,
  an error, or a text that was misunderstood), `tooling`.
- **Weight:** `blocker` (a user story cannot be met even with a detour, or Kachel itself breaks a budget), `high`, `medium`, `low`.

The form of an entry:

    ## 1. A short sentence that says what was wrong
    Kind: missing · Weight: high · Ticket: #360 · Issue: none

    What was wanted, what happened, and which page of the documentation was read.

        -- as it is
        ...
        -- as it should be
        ...

A `bug` or a `blocker` also has an issue, which the main session opens. A finding that lies with the writer and not with Kachel says so.

## 1. The guide of the fakes does not list the fields that a fake niri file needs
Kind: docs · Weight: medium · Ticket: #360 · Issue: none

`kachel doc guide tools` and the `--fake niri=FILE` text say the file has niri's own IPC shapes. A file with the shapes of
the guide's example fails: each output and each of its modes needs `is_custom_mode`, which the text does not mention. The
error names the field but not the struct, and its place is the end of the `outputs` map, not the entry that lacks it.

    -- as it is
    E0513: the fake niri file is not valid: missing field `is_custom_mode` at line 1 column 389
    -- as it should be
    The guide lists the fields of an output and of a mode, and the error names the struct that lacks the field and
    points at it.

## 2. niri can be asked to focus a workspace by id only, not by its number on the monitor
Kind: missing · Weight: medium · Ticket: #360 · Issue: none

`kachel doc kachel/niri` has `focus_workspace: fn(int)`, which takes the id. The number a user says (the `idx` of niri's
`workspaces`) has to be looked up on the monitor first, in the shell, which then depends on the order of the list.

    -- as it is
    niri.focus_workspace(ws.id)   -- after a search of niri.workspaces for idx == n on the focused output
    -- as it should be
    niri.focus_workspace(reference)  -- with a reference of niri's own kind: an id, an index, or a name

## 3. A click has no place, so a press without a drag cannot set a value on a track
Kind: missing · Weight: medium · Ticket: #360 · Issue: none

`on_click` takes no argument: `on_click = fn(p) ... end` is E0301 ("expected fn() -> (), found fn(a) -> ()"). `on_drag`
gives `x` and `dx`, but a press of less than 4 px is a click and never reaches it. A slider can therefore be set by drag,
wheel and keys, but a click on its track does nothing.

    -- as it is
    Box { on_click = fn() ... end }             -- no place of the press
    -- as it should be
    Box { on_click = fn(p) ... end }            -- p has x and y, as on_drag's press has

Again: media/panel.kl, the place of the media panel. A drag on the track jumps the track; a click on it cannot, as the press
has no place. The order asked for a click to jump too, and that part is not done.

## 4. `key` cannot name a parameter or a field: it is a keyword, and the error does not say so
Kind: awkward · Weight: low · Ticket: #360 · Issue: none

`fn next_choice(key: string, ...)`, `match key` and a record field `k.key` are E0101 "expected identifier, found `key`" (the
same for `for k in keys key k.key do`). The language guide has no list of the words that are reserved.

    -- as it is
    error[E0101]: expected identifier, found `key`
    -- as it should be
    error[E0101]: `key` is a keyword, and cannot name a parameter or a field; the reserved words are in the language guide

## 5. A length cannot be scaled by a float, so a size in a formula needs `px(float(...) * f)`
Kind: awkward · Weight: medium · Ticket: #360 · Issue: none

`theme.sizes.row * float(i)` and `value * theme.sizes.slider_width` are E0301 ("expected Length, found float"). The language
guide says that units never mix with other types, which is why; but it gives no example of a length in a formula, so the way
to write one is found only by trial: convert the length to a float, multiply, and make a length of it again.

    -- as it is
    y = theme.sizes.row * float(chosen)                 -- E0301
    -- as it should be
    y = px(float(theme.sizes.row) * float(chosen))      -- or a `Length * float` operator, with the guide showing it

Again: `parts/list.kl`, the height of the cursor (`px(float(theme.sizes.row) - 2.0 * float(theme.sizes.cursor_inset))`) and its
`translate_y`, which needs the same conversion of the length to a float.

Again: `osd/osd.kl`, the width of the track of the short display, `px(float(theme.sizes.osd_track) * float(min(percent, 100)) / 100.0)`.

## 6. The offset of a placed child counts from the corner of the content, inside the padding
Kind: docs · Weight: low · Ticket: #360 · Issue: none

`kachel doc guide styles` says that `x` and `y` move a child "right and down from" one of the nine places of the box. In
practice the place is the corner of the content, inside the box's `padding`: a title placed at `y = -8px` in a frame with
`padding = 14px` sits 6 px below the frame's top edge, not 8 px above it. Seen in the gallery's screenshot.

    -- as it is
    place = TopLeft, y = -8px   -- in a box with padding 14px: 6 px below the top edge
    -- as it should be
    The guide says that the place is measured from the content's corner, inside the padding (or that it is the box's edge).

## 7. A font whose name is computed while the shell runs is drawn in the bundled font, so a chosen font cannot be a project font
Kind: missing · Weight: high · Ticket: #360 · Issue: #406

`derived font = look.font` with `look.font = "Cascadia Mono"`, used as `font = theme.font`, gives W0018 at run time
(`the font Cascadia Mono is not in the project`) and the bundled DejaVu Sans. The same name as a literal in the element
loads the file from `fonts/` and has no warning. The styles guide says a computed name is drawn in the bundled font, so
this is the rule; but it means that a font the user picks while the shell runs cannot be one of the project's fonts.
Worked around in `theme/theme.kl` (`pub fn face`): the name is a literal in the one place of the theme that sets the font.

    -- as it is
    font = theme.font              -- computed: DejaVu Sans, with W0018
    -- as it should be
    font = theme.font              -- the project's face, read from fonts/ for a name the user chose while the shell runs

## 8. A program in a subfolder cannot import the packages of the project by their path
Kind: awkward · Weight: high · Ticket: #360 · Issue: none

The gallery is a program of its own (`kachel run gallery`) and needs `parts` and `theme` of the project root. The root of a
program is the command-line directory, so `import "parts"` in `gallery/main.kl` is E0207 ("looked for the package in
`gallery/parts`"). `import "../parts"` works under `kachel run gallery`, but under `kachel check .` from the project root
the same file is E0207 ("looked for `/…/proj/../parts`"). The docs say paths are relative to the project root, and do not
say which root a subfolder's program has.

What works in both: symbolic links in the subfolder, `gallery/parts -> ../parts` and `gallery/theme -> ../theme`. The
gallery's `main.kl` says so. Written down here because it is awkward: two links to keep in step, and `kachel check .`
also reads them.

    -- as it is
    import "parts"          -- in gallery/: E0207 under `kachel run gallery`
    import "../parts"       -- works only when gallery/ is the command-line directory
    -- as it should be
    The root of a subfolder's program is a setting the command line or the manifest can give, or the docs say how a
    subfolder reaches the packages of its project.

## 9. A program in a subfolder reads no fonts of the project, unless its `fonts` folder is a symbolic link
Kind: awkward · Weight: medium · Ticket: #360 · Issue: none

The fonts are read from `fonts/` of the program's root (finding 8). In `gallery/` a `font = "Cascadia Mono"` gives W0018
("no font file of this family in fonts/") and the bundled font. `gallery/fonts -> ../fonts` fixes it, and the check is clean.

    -- as it is
    W0018: no font file of this family in fonts/ (from gallery/)
    -- as it should be
    The same root as finding 8: a subfolder's program reads the fonts of its project.

## 10. A call that answers `Ok(())` prints `null`, though the guide says a `()` result prints nothing
Kind: bug · Weight: low · Ticket: #360 · Issue: #400

`kachel doc guide calls` says: "The result `()` prints nothing." A function that returns `Result[(), string]` and answers
`Ok(())` prints `null`: the answer is `{"result": null}` in JSON, and the text form prints the null.

    -- as it is
    $ kachel call --socket S workspaces next
    null
    -- as it should be
    (nothing, with exit status 0), as the guide says for `()`; or the guide says that an `Ok(())` prints null.

## 11. `time.now` in a bar makes `kachel test` warn that the JIT cannot compile it, and run on the interpreter
Kind: bug · Weight: low · Ticket: #360 · Issue: #401

`kachel test .` prints for the bar's clock:
`warning[W0011]: the JIT does not compile a call of a standard library native (not compiled yet) yet; this run uses the interpreter`.
The clock works; the warning is noise for every user of `std/time`, and its wording ("not compiled yet ... yet") does not
say what the user can do about it.

    -- as it is
    ./bar/bar.kl:40:45: warning[W0011]: the JIT does not compile a call of a standard library native (not compiled yet) yet; ...
    -- as it should be
    No warning for a std call the JIT does compile; for one it does not, a sentence that says what the user can do.

Again: `kachel test .` of the shell, now for `bar/bar.kl:43` and with another text: `warning[W0011]: the JIT does not compile a service
of the standard library (time, processes, niri, shell) outside a session yet; this run uses the interpreter`.

## 12. `shell.window` shows nothing, and says nothing, for content that is not a `Window`
Kind: awkward · Weight: low · Ticket: #360 · Issue: none

`shell.window(Gallery {})` with a root that is a `Column` and not a `Window` opens a host surface that shows nothing. The
surfaces guide says what `shell.window` renders outside a `Window` is not shown, and names W0014 for popups and panels only.
The first probe of the gallery had this mistake and the run printed no warning.

    -- as it is
    (no output; the host surface is empty)
    -- as it should be
    warning: shell.window renders only Window elements; this root is a Column (and is not shown)

## 13. A bar keeps the height it opened with: a theme that changes `sizes.bar_height` does not resize it
Kind: missing · Weight: medium · Ticket: #360 · Issue: none

`shell.bar` takes its `height` once, when the bar opens. Changing the theme's `bar_height` with `state.set path=theme`
leaves the surface at 36 px (checked: `tree` and the surface size stay `h 36`). The components of the bar follow the
theme; the surface does not. Worked around by reading the height once in `main.kl`; the limit is written here.

    -- as it is
    shell.bar({output, anchor = Top, height = theme.sizes.bar_height}, ...)   -- read once, at the opening
    -- as it should be
    A height that a binding can give (as a `Window` size does), or an action that resizes a bar in place.

## 14. The JSON of a state is not documented: a `Length` is a number of pixels, a `Color` is `#rrggbbaa`
Kind: docs · Weight: low · Ticket: #360 · Issue: none

`state.set` and `state.get` take and give the values as JSON, and the guides do not say how a `Length`, a `Color` or a
`Motion` is written. Found by trial: `"size": 9` is accepted for a `Length` and `"size": "9px"` is E0006; a color is read
back as `"#221f26ff"`; a `Motion` is `{"Ease": 230}` and `{"Spring": {"bounce": 0.25, "duration": 420}}`.

    -- as it is
    (not written)
    -- as it should be
    The value forms of `serde`: a Length is its number of logical pixels, a Color its `#rrggbb` or `#rrggbbaa`, a Motion its variant.

## 15. The guides do not say from which number a workspace's `idx` counts
Kind: docs · Weight: low · Ticket: #360 · Issue: none

`kachel doc kachel/niri` says `idx` is "the position on its output", and does not say whether the first workspace is 0 or 1.
The bar marks are named `ws-IDX` and `kachel call workspaces focus N` takes `N` as the `idx`; the fakes and the tests count
from 1, as niri's own numbering does. Whether that is right for the niri of a user is not checked here (no niri here).

    -- as it is
    idx: the position on its output
    -- as it should be
    idx: the number of the workspace on its output, from 1 (or 0), as niri numbers it

## 16. A `~` on the `x` or `y` of a placed child does not glide: the child jumps, while `translate_x` and `translate_y` glide
Kind: bug · Weight: medium · Ticket: #360 · Issue: #399

`kachel doc guide motion` says a length glides with `~`. A child of a `Box` that is placed (`place = TopLeft`, with `y`
or `x` set to a value that `~` glides) jumps to its new place in one frame: recorded with `kachel inspect record
do=scroll node=#slider`, the knob's `x` went from 123 to 131 in the first frame, then rested. The same value written as
`translate_x` (a transform, which does not change the layout) glides with the spring: 123, 131, 133.8, 133.35, 133.3. The
list's cursor, moved the same way, showed the same jump, and the gallery now uses `translate_y` for it.

    -- as it is
    Box { place = MiddleLeft, x = value * w ~ Spring(...) }     -- jumps
    -- as it should be
    Box { place = MiddleLeft, translate_x = value * w ~ Spring(...) }   -- glides (the workaround used in parts/slider.kl)

## 17. The form of the file for `--fake time=FILE` is only in the guide `services`
Kind: docs · Weight: low · Ticket: #359 · Issue: none

Whoever starts a headless shell reads `kachel run --help` and the guides `inspector` and `tools`. They name the option, not the form.

    -- as it is
    --fake time=FILE, in the help, in `inspector` and in `tools`
    -- as it should be
    The same, with the form or with "see `kachel doc guide services`".

## 18. Guides send the reader to `examples/bar`, `crates/` and ADRs, which a user of the binary does not have
Kind: docs · Weight: medium · Ticket: #359 · Issue: none

    -- as it is
    a link to a file of Kachel's repository
    -- as it should be
    The example in the guide itself, or no reference.

Again: the audio guide (its sections "The OSD (`examples/bar/osd.kl`, #290)" and "In the sample bar", `examples/bar/sound.kl`), the
surfaces guide ("Panels": `examples/bar/osd.kl` and `examples/bar/calendar.kl`), and the brightness guide ("Keys and the OSD").

## 19. `record` without `do=` answers "nothing changed", which reads like a failure
Kind: tooling · Weight: low · Ticket: #359 · Issue: none

A film strip of a shell at rest is empty by design, but the answer does not say that an action was missing.

    -- as it is
    nothing changed
    -- as it should be
    nothing changed: no action was given (`do=click node=#id`), and nothing moved by itself

## 20. The tree gives `painted` only where the painted box differs from the layout, and `bounds` leaves out a transform
Kind: docs · Weight: medium · Ticket: #360 · Issue: none

The cursor of a list is moved by `translate_y`. The `tree --json` of the gallery gives its `bounds` at the layout, y 124 and
h 30, and a `painted` box at y 125. A box with no transform has no `painted` key at all. The inspector guide names `painted`
only for the thumb of a scroll bar and for `record`, and does not say that it is absent where it equals the bounds, or that a
transform moves it and not the bounds.

    -- as it is
    "bounds":{"x":20.0,"y":124.0,"w":280.0,"h":30.0} ... "painted":{"x":20.0,"y":125.0,"w":280.0,"h":30.0}
    (a knob without a transform: "bounds" only, and no "painted" key)
    -- as it should be
    The guide says: `bounds` is the layout box, `painted` the box that is drawn after the transforms, and `painted` is
    given only when it differs from `bounds`.

Again: the drag test of the media panel (tests/media-panel-mouse.sh). The slider sits in a frame that the panel moves with
`translate_x`; the `bounds` of the tree are the layout without that move, so a pointer at the centre of the bounds hits the stage
background (its `on_click` closes the panel). The test presses the nodes by `node=` instead.

## 21. `find` gives no bounds, and `tree --json` puts a node's `id` after its children, so a test cannot read a node's box by its id
Kind: awkward · Weight: medium · Ticket: #360 · Issue: none

`find id=NAME` gives the surface, the path, the type and the id, and `tree` in text form gives the bounds with no id. To
read the box of a node with an id, a test must take the path from `find`, and then count the lines of the text tree by
their indentation to find the one with that path. In the JSON a node's `id` is its last key, after its `children`, so
matching a line that has the id finds the node's last child. The shell's tests of this round have a helper for it; every
test that reads a box would have to carry the same helper.

    -- as it is
    insp --json find surface=bar-DP-1 id=prompt     -> {"path":"0/0/0/0/0","type":"Box","id":"prompt"}
    -- as it should be
    insp --json find surface=bar-DP-1 id=prompt     -> {"path":..., "type":..., "id":..., "bounds":{...}, "painted":{...}}

Again: `settings/settings.kl` and the tests of the settings (#362): the frame of a panel is found by the painted y of its title, as `node_chunk` gives no box for a node with children.

Again: tests/media-panel-mouse.sh: the box of the frame `panel-frame` cannot be read by its id in the JSON (the id comes
after the children), so the test takes the slider's node and not the frame's box.

## 22. A child of a box fills the box's width only through its own width, which the styles guide does not say
Kind: docs · Weight: medium · Ticket: #360 · Issue: none

The rows of a list should be as wide as the list. A `Column { align = Stretch, RowItem ... }` inside the list's `Box`, with no
width of its own, gave rows of 178 px, the width of the longest row; the note stood right behind the name. Setting
`width = theme.sizes.list_width` on the `Column` gave rows of 280 px. The styles guide says `align` works on the cross axis
(`Stretch` among the values) and that a `Box` starts with `align = Start`, but not what a stretched child fills: the
container's width, or the width of the container's own content.

    -- as it is
    Box { width = 280px, Column { align = Stretch, Row {...} } }   -- rows 178 px wide
    -- as it should be
    The styles guide says that Stretch makes a child as wide as the inner width of its container, and that a container
    that sizes itself to its content gives its children that content's width.

## 23. `query symbols` shows a doc comment only in `--json`, where the language guide says it is shown
Kind: bug · Weight: low · Ticket: #360 · Issue: #402

The language guide says: "A `---` comment above an item is its doc comment (`query symbols` shows it)". The text form of
`kachel query symbols` prints the signature of each item and no doc comment; the `--json` form has a `doc` key.

    -- as it is
    $ kachel query symbols parts/slider.kl
    pub fn parts.Slider: fn({id: string, on_change: fn(float) -> (), value: float}) -> Element
    -- as it should be
    the same line, and under it the doc comment, as the guide says (or the guide says that only --json has it)

## 24. A doc comment has no place for the text of one parameter
Kind: missing · Weight: low · Ticket: #360 · Issue: none

Each part of the shell has one doc comment, and the parameters are described in it by name, one line each, as the
language guide lets a doc comment have several lines. `query symbols --json` gives that one string. A tool that shows a
parameter's text beside the parameter (a hover, a signature help) cannot find which line belongs to which parameter, unless
each line starts with the parameter's name in a fixed form.

    -- as it is
    --- `title` is the text in the gap of the line, `edge` is `Top` or `Bottom`, and `body` is the content.
    -- as it should be
    A doc comment of a parameter in a form the tools read, such as a line `--- @title the text in the gap of the line`
    (or the guide names a form for it).

## 30. A duplicate key in a `for` is an `Error` node in the tree, and nothing reaches stderr or `logs`
Kind: bug · Weight: medium · Ticket: #361 · Issue: #403

Two items of a `for` with the same `key` (here a `Status` whose key list had `Esc` twice, once from the panel and once from
the common keys) turned the whole list into one `Error` node. `kachel inspect tree --json` gives the reason (E0508, "two items
of a `for` in an element have the same key"), but the run prints nothing to stderr and `logs` is empty. A headless test that
only reads the text of the screen sees a missing panel content with no message. The compile check does not see it either,
since the keys are computed at run time.

    -- as it is
    (run prints nothing; tree: Error [..] props {code: "E0508", message: "two items of a `for` ..."})
    -- as it should be
    warning[E0508]: two items of a `for` in Dup have the same key "a" (at main.kl:5); the element is shown as an error

## 31. A program cannot move the focus to a field that already exists
Kind: missing · Weight: medium · Ticket: #361 · Issue: none

The panels keep their own focus in a state, so that the arrows move it over their items. A panel with a search has to put
the focus into a field that is already on the screen (a field that stays while its list filters). The guides give
`autofocus = true` for a field that appears new, and Tab for the others, but no call sets the focus of a node. The gallery's
search works only because `/` creates the field, so the field is new when it appears.

    -- as it is
    if searching then TextField { ... autofocus = true, ... } end   -- works: the field is new
    -- as it should be
    a focus call for a node id, or an `autofocus` that follows a state change of a field that stays (the guide says so)

Again: `settings/settings.kl` (#362): the search field is mounted only while the search is open, with `autofocus`, so that `/` gives it the focus; a field that exists already cannot be given the focus.


Again: `settings/network.kl` (#382): the name and the password of a hidden network are fields only while the cursor is on them, mounted with `autofocus`, so that the keys of the page can give them the focus; the other fields of the page are drawn as boxes.

## 32. A `Box` does not centre a child on its cross axis, so a text on a line of one pixel hangs below it
Kind: docs · Weight: low · Ticket: #361 · Issue: none

`kachel doc guide styles` says `align` places the children on the cross axis and a `Box` starts with `align = Start`, and
gives `Center` as a value, but not that a `Box` stacks its children so that `align` and `justify` do not centre them
vertically in a box of a fixed height. The text of a title on a one-pixel gap was drawn from the top of the box and hung
7 px below its line. A `Row` with `align = Center` centres it.

    -- as it is
    Box { height = 1px, align = Center, justify = Center, Text { text = "control" } }   -- text starts at the top edge
    -- as it should be
    Row { height = 1px, align = Center, Text { text = "control" } }                     -- text centred on the line

## 33. A call of `if` with `elif` is "undefined name", with no hint that the language has no `elif`
Kind: awkward · Weight: low · Ticket: #361 · Issue: none

The language guide has `if ... then ... else ... end` with no `elif`. Writing one gives `error[E0201]: undefined name `elif``
at the word, with no hint that the form is nested `if`.

    -- as it is
    error[E0201]: undefined name `elif`  (label: not defined in this scope)
    -- as it should be
    error[E0201]: `elif` is not a keyword of Kachel; write a nested `if ... else if ... end end`

## 34. A variant of an enum from another package is "not a variant of any enum in scope", with no hint to qualify it
Kind: awkward · Weight: low · Ticket: #361 · Issue: none

An enum `Cmd` of the package `parts` is used in `panels` as `Prev` and gives E0201 ("not a variant of any enum in scope"). The
name has to be written `parts.Prev`. The guide says a bare variant name must be unique in its package (E0213) but not how a
variant of another package is named.

    -- as it is
    error[E0201]: undefined name `Prev`  (label: not a variant of any enum in scope)
    -- as it should be
    error[E0201]: undefined name `Prev`; the variant of `parts.Cmd` is written `parts.Prev`

## 35. A panel in a window is not a surface: it is skipped with W0014, and a demo of a floating surface needs a bar
Kind: docs · Weight: medium · Ticket: #361 · Issue: none

`kachel doc guide surfaces` says a panel in a window is not shown (W0014), and that is what happened: the gallery's floating
dialog, a panel inside its window, never became a surface. The gallery had to put the dialog on a bar of one line on each
output. The warning text says that a panel needs an output, which is
true, but a reader of the window example does not learn that the way to show a floating surface from a window is a bar.

    -- as it is
    warning[W0014]: panel `0/0/0/0/0/21[0]0/0` is skipped: a panel needs an output, and `shell.window` belongs to none
    -- as it should be
    the same warning, and the window guide says: a floating surface of a window is shown from a bar on an output (the bar of one line)

Again: `polkit/dialog.kl`, `Over`: the administrator dialog is a `Floating` too, so it sits in a bar of its own (`main.kl` wraps the
bar in it), and `Over` repeats the three lines of `osd/osd.kl`'s `Over` for the same reason.

## 36. Without niri a call has no monitor that has the focus; the program must keep its own list of outputs
Kind: missing · Weight: low · Ticket: #361 · Issue: none

`kachel call panels toggle control` has to open the panel on "the focused monitor". With niri it is the monitor of the
focused workspace. Without niri (and in the headless runs of the tests) `niri.workspaces` is empty, so the program keeps its
own list of the monitors that `shell.each_output` reported, and uses the first. The guides give no call for the monitors of
a shell without niri, nor a way to ask which output the calling shell is on.

    -- as it is
    (no monitor has the focus) for `kachel call` without niri
    -- as it should be
    a source of the outputs of `shell.each_output` (the names it reported), and the guide of `calls` names the monitor a call
    should use without niri

## 37. A program cannot read the place or the size of an element, so a panel that hangs from a module needs the widths of the modules
Kind: missing · Weight: high · Ticket: #361 · Issue: none

A panel opens under its module of the bar, so its place depends on the widths of the modules to its right. The bounds of the tree
are for the inspector only; no function, `on_layout` or prop gives a component its own box or the box of another element. The
ticket that adds modules would have to change the widths in two places. The widths are now one table, `modules` in `bar/modules.kl`,
and `centre_of` reads it; the panels get the centre as a function prop. Nothing else in the shell knows a width of a module.

    -- as it is
    bar/modules.kl: modules = [{name = "calendar", width = clock_w}, {name = "control", width = module_w}]
    -- as it should be
    an element that reports its box, e.g. `on_bounds = fn(b) ... end`, or the guide says that a popup anchored to the element
    is placed under it without the program computing a place

Again: bar/modules.kl and bar/bar.kl: the media module is added in two places, the table of the modules (its width, the order
from the right) and the row of the bar (where it stands). The module is shown only while a player is listed, so the table is derived.

## 38. A `let` of state in a component is read once, so a cursor that reads the state in a `let` does not move, and no diagnostic says so
Kind: awkward · Weight: high · Ticket: #361 · Issue: none

The calendar cursor bound its row and its column with `let (row, col) = cell_of(..., cursor_of(t))` in the function that builds it.
The keys changed the state, the day moved in the state, and the ring stayed on today: nothing in the tree or the check says why.
The guide says it ("Still made once: ... a plain `let` of a prop or of state"), in "What follows its state", far from the
examples of the tree. The fix is a function call in each prop (`translate_x = px(float(cursor_col()) * day_w()) ~ ...`), which
follows the state.

    -- as it is
    fn grid_cursor(t: Time): Element
      let (row, col) = cell_of(year, month, cursor_of(t))   -- read once
      Box { translate_x = px(float(col) * day_w()) ~ theme.motions.cursor, ... }
    -- as it should be
    a warning (W-code) for a `let` in a component that reads state, naming the prop to write instead, or the `let` is made
    again when the state changes

Again: media/label.kl: a `let ink = ...` of the prop `open` was read once, so the module kept the colour of its first open or
closed state. The colour is now written in each property.

## 39. A panel does not take the font of the tree it is written in, and no guide says whether it does
Kind: docs · Weight: medium · Ticket: #361 · Issue: none

The stage and the floating surface are panels, so the text of the control center came in the bundled font, while the bar
(`theme.face`, a `Row` with `font = "Cascadia Mono"`) shows its text in Cascadia Mono. The styles guide says that `font` is
inherited "until one sets its own", and the surfaces guide says that a panel is a surface of its own; neither says whether the
inheritance crosses a surface.

Fixed: `theme.face` is at the root of each panel (`panels/stage.kl`, `parts/floating.kl`), so the text of a panel is in the font
of the shell: the tree shows `"font":"Cascadia Mono"` on each text (`tests/panels-fit.sh`). The guides still do not say that a
panel sets its own font at its root.

    -- as it is
    (surfaces guide, "Panels") a panel is "a surface of its own"; (styles guide) font "passes on to its children"
    -- as it should be
    one sentence in the panels section: "A panel's text does not inherit font, size or color of the tree it is written in; set them at its root"

## 40. A text wider than its row is cut at the edge of its clip with no ellipsis and no warning
Kind: awkward · Weight: medium · Ticket: #361 · Issue: none

The status line of the control center has four keys; at the default gaps its last item ("? keys") is a few pixels wider than the
312 px of the content. The text is cut where the clip of the content is, with no "…" and no diagnostic, so the "s" of "keys" is not shown.
The styles guide says that a line wider than its own box is cut "and ends in '…'"; the cut here is at the clip of a parent, which
the guide does not mention. The fix was a smaller gap (`status_gap`) and a wider calendar, found by looking at the picture.

    -- as it is
    Row { gap = 16px, ... 4 items } in a 312 px Scroll -> "? ke" cut, no "…", no W-code
    -- as it should be
    W-code or "…" at the clip, or the guide says a text in a clipped parent is cut without "…"

## 41. A box has no clip, so a `Scroll` with its bar hidden is the only way to cut content to a frame that moves
Kind: missing · Weight: medium · Ticket: #361 · Issue: none

A frame that grows while its content keeps its final layout needs its content cut at the frame's edge. The nodes have no `clip`
or `overflow` prop (the styles guide names none), so the content is put in a `Scroll` with `bar_width = 0px`. That works, but a
`Scroll` still takes the wheel when its content is longer than its box, and its name says a scrolling list. A `Box` with `clip =
true` (or the guide saying that a `Box` with `paint` and children does not cut them) would say what is meant.

    -- as it is
    Scroll { width = span ~ motion, height = h ~ motion, bar_width = 0px, for n in shown key n do ... end }
    -- as it should be
    Box { clip = true, width = ..., height = ..., ... }, or the guide says which element cuts its children and which does not

## 42. A panel's height is a number the program cannot measure from its content, so it is kept in the table and checked by a test
Kind: missing · Weight: medium · Ticket: #361 · Issue: none

A panel with no `height` is as large as its content, but its frame has to move from 0 to its height, so the program needs the
height as a number. It cannot read the height of its content (see 37), so the table holds it: 267 px for the control center and
262 px for the calendar, with the status line and one padding under it. `panels-fit.sh` checks the padding of 14 px between the
status line and the frame, so a change of the content shows as a failing test and not as an empty strip.

    -- as it is
    control_h = 267px, calendar_h = 262px   -- measured from the tree, set by hand
    -- as it should be
    a frame that animates to the height its content has (a measured size, or `height = content` while it moves)

Again: panels/media.kl: the height of the panel is 324 px, set by looking at the pictures; the list is a window of three rows
so that the height holds any number of players, and a panel with one player has a gap below the status line.

## 43. `insp wait` does not refresh a glide that moves only the paint, so a key's glide is read from a `record`
Kind: awkward · Weight: low · Ticket: #361 · Issue: none

A `translate_x` that changes with a key is not in the layout, and after `insp key` and `insp wait` the tree still gives the `painted`
box of before the key. The same key recorded with `record do=key` shows the glide in its course. The inspector guide says that
`painted` is given "where it differs from the layout"; it does not say that the tree is stale after a key until a frame is drawn.

    -- as it is
    insp key key=l; insp wait; insp tree   -- painted x of the cursor is the one before the key
    -- as it should be
    `wait` draws the frames it waits for, or the guide says that a tree after a key is read from a `record`

## 44. The frames of a `record` are not spread evenly, although the guide says they are
Kind: docs · Weight: low · Ticket: #361 · Issue: none

`record ... frames=25 for=400ms` gives frames at 0, 16, 32, ... 160, 176, 208, 224, ... (the gap from 176 to 208 is 32 ms, between
two steps of 16). The inspector guide says "the frames of the motion spread evenly over it". A test that reads the value at 50 ms
takes the frame at 48 ms, which it does not have to be; the tests use the frame at a known time from the JSON `frames` list.

    -- as it is
    frames: [0,16,32,48,64,80,96,112,128,144,160,176,208,224,240,256,...]
    -- as it should be
    evenly spread frames (as the guide says), or the guide says that the frames are at the times of the motion's own steps

## 50. A child that its container stretches on one axis cannot fill the other, so a panel laid over a bar shrinks the bar
Kind: awkward · Weight: high · Ticket: #373 · Issue: none

The short display must sit over the bar of each output, so `main.kl` wraps `bar.Bar` in a root that also holds the display.
Each wrapper fills one axis only: a `Box` with `align = Stretch` gives the bar the surface's width, but the bar keeps its
content height (26 px in a 36 px surface, so the ground of the bar is a strip). A `Row` with `align = Stretch` gives the
height, but the bar keeps its content width (277 px of 1920). The form that kept the bar's pixels is a `Box` with
`justify = Center` and a ground fill of its own, so the ground is painted twice (a screenshot of the bar is byte-identical to
the bar without the overlay). The styles guide says that `align = Stretch` works on the cross axis, not how a child fills the
other axis when its container is stretched.

    -- as it is
    Box { align = Stretch, bar.Bar {...}, Panel {...} }    -- the bar is 1920 x 26 in a 36 px surface
    Row { align = Stretch, bar.Bar {...}, Panel {...} }    -- the bar is 277 x 36
    -- as it should be
    a way to lay a panel over a bar that keeps the bar at the size of its surface (a `grow` or a size given to a component
    call, or a stack), or the styles guide says what a child of a stretched container fills

## 51. The fake niri file does not list its keyboard layouts, and the guide of the fakes does not say the key exists
Kind: docs · Weight: medium · Ticket: #373 · Issue: none

`kachel doc guide services` lists the keys of `--fake niri=FILE` as `outputs`, `workspaces`, `windows` and `events`. A file
with `"keyboard_layouts": {"names": [...], "current_idx": 0}` gives `niri.keyboard_layouts()`, and an event
`{"after_ms": N, "event": {"KeyboardLayoutsChanged": {"keyboard_layouts": {...}}}}` changes it. Both were found by trial;
nothing in the guides names either.

    -- as it is
    the fake file has four keys (the guide's list), and the layouts are not in the text
    -- as it should be
    the guide lists `keyboard_layouts` with its form, and the event that changes it

## 52. niri has no reader of the focused output, so every shell writes its own
Kind: missing · Weight: medium · Ticket: #373 · Issue: none

`kachel/niri` gives `focused_window` and the workspaces with `is_focused`, but no output that has the focus. The short display
needs it to show on the focused monitor only, and takes `bar.focused_output(niri.workspaces)` from the bar package, which is
written there for the same purpose. Any other shell would copy it.

    -- as it is
    bar.focused_output(niri.workspaces)    -- a function of the bar package, written by hand
    -- as it should be
    niri.focused_output()                  -- the output of the workspace that has the focus, `Option[string]`

## 53. A watch of Caps Lock keeps a 150 ms timer running while the shell runs, as there is no event for the light
Kind: missing · Weight: medium · Ticket: #373 · Issue: none

The short display has to notice a change of Caps Lock while it is hidden, and there is no other way to notice it: `kachel/keyboard`
reads the LEDs every 150 ms while a binding or `shell.on_change` follows `caps_lock()` (`kachel doc kachel/keyboard`, "Following
it"), and a shell that shows the light always follows it. So a thread reads the LEDs while nothing is shown. The other sources of
the display (audio, brightness, niri) are events and run no timer. The inspector's `wait` answers at once in the test
(`osd-timeout`), so the frame clock is idle; the poll itself is not stopped, and the test does not show it. Not checked on a
real keyboard. It is no blocker: the display works, and whether the poll counts in the budget at rest is measured on the laptop (#383).

    -- as it is
    a 150 ms poll for as long as one watch follows the light
    -- as it should be
    a change source for the light (an event of the kernel), or a way to follow the light that costs nothing while no program
    shows it. The choice between them is the user's.

## 54. A call cannot answer a set that the service refuses later, so `kachel call brightness up` says nothing of a refusal
Kind: missing · Weight: medium · Ticket: #373 · Issue: none

`brightness.set` answers through a callback, after logind. An offered function answers at once (`kachel doc guide calls`: E0049
when it waits more than 5 s), so `brightness up` answers `Ok(())` when the set is sent, and a refusal of logind is printed to the
program log only. The display shows nothing for a refused set, as the value goes back to the kernel's, so the user sees no card
and the command line sees no error.

    -- as it is
    kachel call brightness up    -- prints nothing and exits 0 when logind refuses
    -- as it should be
    a function that `calls.offer` offers may answer after a callback (as `activation_token` does), or a set that is sent can
    be waited for

Again: `kachel call session suspend` (`session/session.kl`, #378) answers `Ok` when the suspend is sent; a refusal of logind is printed to the program log only, as here.

## 55. A panel's margin counts from the surface's edge, so a card that stands 96 px above the edge has a margin 20 px less than its padding
Kind: docs · Weight: low · Ticket: #373 · Issue: none

The shadow of a card needs a clear padding inside the panel (the surfaces guide: "give the panel a clear padding"), and `margin`
is "the gap to the edges the panel sits on". So the card stands `margin + padding` from the edge. The short display uses
`margin = osd_bottom - shadow_blur` and `padding = shadow_blur`. The guide names neither the sum nor the padding's effect on the
card's place.

    -- as it is
    margin = 76px, padding = 20px       -- for a card 96 px above the edge
    -- as it should be
    the guide says the card's edge is `margin + padding` from the edge of the output, or that a panel's padding is outside its card

## 56. A timer cannot be cancelled, so a card that starts its time again counts its changes
Kind: awkward · Weight: low · Ticket: #373 · Issue: none

`time.after(d, f)` returns nothing, so a change that starts the 1.5 s again cannot end the earlier timer. The display keeps a
counter, `generation`, and each timer hides the card only when it is the timer of the last change. The old timers are one-shot
and end by themselves, but each is a timer until it fires.

    -- as it is
    time.after(theme.osd_hold, fn() hide_if(mine) end)   -- no handle; `mine` is the counter
    -- as it should be
    a handle from `time.after` that `time.cancel` ends, or the guide says that a timer ends when its callback has run

Again: the lock screen (`lock/screen.kl`, #378) runs its shake, its wait and its breath on `time.after`, and each timer ends only its own change: a generation number or a step number says which one is current.

## 57. `record` takes only some actions as `do=`, the guide does not list them, and a call cannot be recorded
Kind: docs · Weight: low · Ticket: #373 · Issue: none

`kachel inspect record do=call target=volume name=up --out FILE` answers `E0025`: `do` must be click, key, pointer, scroll,
state.set, type or window. The inspector guide names `click` and `state.set` and no list. A card that a call opens is therefore
recorded by calling first and then `record for=...`, which starts after the change.

    -- as it is
    E0025 gives the list; the guide gives two examples
    -- as it should be
    the guide lists the actions of `do`, and says whether a change made by a call can be recorded

## 58. The brightness guide binds the niri keys to `brightness change`, which the binary does not offer
Kind: docs · Weight: low · Ticket: #373 · Issue: none

`kachel doc guide brightness`, "Keys and the OSD": the niri binds call `kachel call brightness change +5`, and the guide says "the
niri keys call the bar". No guide offers a `brightness change` call, and "the bar" is the sample shell of `examples/bar`. A reader
of the binary has no call name to follow. The short display offers `brightness up` and `down`, in the form of the volume calls.

    -- as it is
    kachel call brightness change +5   -- from a bar that the guide does not show
    -- as it should be
    the guide says that a program offers its own call names, with the offer in the guide itself (as `calls` does)

## 70. A window's children do not fill its height, so the status line of a tall window sits under the content
Kind: docs · Weight: medium · Ticket: #362 · Issue: none

A mistake of the program, not of Kachel: a child that stretches to the window does not shrink a content that is taller than
it. The page held more than the window's height, so the status line stood under the window. What makes a page fill the rest
of a window is in 81.

## 71. A font cannot be chosen at run time: the project has one family, and a name that is no family is drawn in DejaVu
Kind: missing · Weight: high · Ticket: #362 · Issue: #406

The look page should offer monospaced fonts. `fonts/` holds three files of one family, Cascadia Mono. With
`font = "Cascadia Mono Light"` (a weight as a name), the check gives W0018 "the font Cascadia Mono Light is not in the project"
and the bundled DejaVu Sans. Finding 7 says the same of a computed name. A choice therefore needs one literal per font in
`fonts/`, and there is one font. The look page has a font row: it offers two choices, Cascadia Mono and DejaVu Sans, and DejaVu
Sans is not monospaced. The detour would have been to bundle a second monospaced font in `fonts/`, which was not this ticket's
to do.

    -- as it is
    font = "Cascadia Mono Light"     -- W0018, the text in DejaVu Sans
    -- as it should be
    a face that a name chosen at run time selects among the fonts of `fonts/`, or a list of the fonts the project has.

Fixed in #406: a name that is computed at run time selects among the families of `fonts/`. The look keeps the font as a name,
and the look page offers the two there are: `Cascadia Mono` and DejaVu Sans, which Kachel brings and an element names with
`font = ""`. The list is fixed (`theme.fonts`), as a program cannot read which fonts the project or the computer has.

## 72. A program cannot read an environment variable, so the path of the defaults file is a constant
Kind: missing · Weight: medium · Ticket: #362 · Issue: none

The ticket names the defaults file by the variable `PROMPT_DEFAULTS`. `std/fs`, `std/proc` and the prelude have no way to
read a variable of the program's own environment: `std/proc` only sets variables for a child. The defaults file is
`fs.config_dir()` + `/kachel/defaults.json`; `XDG_CONFIG_HOME` moves it, which the tests use.

    -- as it is
    no function reads `PROMPT_DEFAULTS`
    -- as it should be
    `std/env` (or `std/fs.env(name)`) gives the value of a variable, or None when it is not set.

## 73. `kachel/settings` has one set of defaults, so a second file below the user's own needs a plan of its own
Kind: awkward · Weight: medium · Ticket: #362 · Issue: none

`settings.Plan` takes the defaults as one value, fixed when the program starts. The look has a file of the user and a
read-only defaults file below it: a value is the user's, else the defaults file's, else the built-in one, and a later
change of the defaults file must reach a value the user did not set. The workaround: both files are plans of the same record
whose fields are all `Option`s (None is "not set"), read with `settings.current`; a pure function resolves the value in use,
and a value equal to the one below is not written, so that the defaults still reach it. The defaults plan is never written.

    -- as it should be
    a plan that takes a file of defaults as a layer: its values are read from the file, and they are the defaults of the
    plan's own file, with the same broken-file handling.

## 74. A call of a closure that a derived value holds is kept when the page changes, so a page's content stayed on the next page
Kind: bug · Weight: high · Ticket: #362 · Issue: #405

Each page of the settings has `below: fn() -> Element`, the sample on the look page and the keys on the about page. In the
window, `Column { Text {...}, Rows {}, current_page.below() }` showed the sample on the about page after a move to it: the
call has no argument that changes, so its part of the tree was not made again. The guide says a call is made again when one
of its arguments changes. The workaround is a keyed `for`, as the panels use it: `for p in [current_page] key p.name do ... p.below() ... end`.

    -- as it is
    current_page.below()                      -- kept when current_page changes
    -- as it should be
    a call of a function value that is read from a changed value is made again, or the guide says that a call without
    arguments is kept.

Fixed in #405: such a call is made again when the function it calls changes.

## 75. A dialog's question runs out of its window with no ellipsis, as its text has no width
Kind: bug · Weight: medium · Ticket: #362 · Issue: none

`parts.Dialog` draws its question in a `Text` without a width. In a window 720 px wide a question of 95 characters ran past the
window's edge, and its last words were cut by the edge. The styles guide says a text wider than its box ends in "…", but the
box of this text is its own width. The question was shortened. Also the lines of the page's problem text needed a
`max_width` of their own.

`parts.Dialog` has a width now, and its question is a wrapping `Row` of one `Text` for each word, as a `Text` is one line.
The administrator's dialog (#380) breaks its lines by a function of its own.

    -- as it should be
    a `Text` with a `max_width` breaks over lines when `wrap = true`.

## 76. A list with a width given as a number cannot fill its column, and a narrow window cuts its rows
Kind: docs · Weight: low · Ticket: #362 · Issue: none

`parts.List` took a fixed width. At the smallest settings window it ran past the edge, and the notes of its rows were cut
with no ellipsis. Kachel has the way: the list and its rows have `align_self = Stretch`, and the cursor, a layer as wide as
the rows, is a box in the same column with a negative margin. `width` is the least width of a list now.

## 77. A list marks one row with its dot, so a list whose rows can each be changed has no way to mark them
Kind: awkward · Weight: low · Ticket: #362 · Issue: none

`parts.List` gives the accent dot to the row `chosen`. The settings mark each row the user has changed. `parts/list.kl` got a
`marked` list of flags (empty keeps the one chosen row), which is a small change of the shared component.

    -- as it should be
    each row carries its own mark, or the list takes the flags of the rows.

## 78. A handler for a key answers a bool, and a click handler must answer nothing, so a key function needs a wrapper to be a click
Kind: awkward · Weight: low · Ticket: #362 · Issue: none

`on_key` returns `bool`, which says whether the key was taken; `on_click`, `on_choose` and `on_change` return `()`. A
function that both answers a key and runs on a click (`start_search`) fails in the second place with E0301, "expected
fn() -> (), found fn() -> bool". The error says the types, not the way out, which is a wrapper that discards the answer (`fn
discard(b: bool) end`).

    -- as it should be
    the guide says it in one place, with the wrapper, or the handler takes the answer it gives and discards it.

## 79. The bottom title of a calendar frame looks cut (not a bug)
Kind: docs · Weight: low · Ticket: #362 · Issue: none

Not a bug. The picture has a transparent margin around the frame, and light text over that margin is not visible on a white
background, so the title seemed to be cut by its own 1 px row. The title stands on the line of the frame, as a top title
does, and it is painted whole. The picture is not a reliable proof of a cut: the test reads the painted height instead.

    -- as it is
    a picture with a transparent margin, shown on white: the light text over the margin seems cut.
    -- as it should be
    a picture on a background of its own colour, or a note in the docs that the margin is transparent.

## 80. A program cannot read the version of the shell it runs in
Kind: missing · Weight: low · Ticket: #362 · Issue: none

The about page shows the version. Kachel's own `--version` is not a value a program can read, so the page runs
`kachel --version` with `std/proc` and shows its first line. That works when `kachel` is on the PATH, and it costs a process
when the page is read.

    -- as it should be
    a value of the running program, or of `kachel/shell`, with the version of the binary.

## 81. What makes a scroll take the height that its window has left is not in one place of the docs
Kind: docs · Weight: medium · Ticket: #362 · Issue: none

First written down as a missing feature, which it is not. The page of the settings window had a fixed height, as `grow = 1`
alone on the `Scroll` kept the height of its content. It takes three things: `grow = 1, shrink = 1, min_height = 0px` on
every level from the root of the window down to the `Scroll` (one level without them keeps the height of the content for all
under it), and `shrink = 0` on the lines that must keep their height, such as the status line.

    -- as it is
    Scroll { grow = 1, ... }                                 -- as tall as its content, the foot is out of the window
    -- as it should be
    the surfaces guide shows a window with a page that scrolls and a foot that stays, with these properties on each level.

## 135. Pinned texts cannot stay over a restart: the clipboard keeps its history in memory only, and the order asks for them to stay
Kind: docs · Weight: medium · Ticket: #376 · Issue: none

`kachel doc kachel/clipboard` says the history is "in memory only" and "ends with the shell (ADR 0115)". The order wants pinned texts
to stay over a restart "as the guide allows". The guide allows none, so the pins last while the shell runs, and a pinned picture's row
says "this run". A text that a program keeps in its own file would be a copy of what ADR 0115 keeps out of files. The choice is the
user's.

    -- as it is
    a pin is a list of ids in the shell's memory, lost at the restart
    -- as it should be
    the guide says whether a program may keep pinned copies in a file, and how that file is protected (see 146)

## 136. A text of the history is its first 1000 characters, so a longer text cannot be pinned whole and its line count stops at 1000
Kind: missing · Weight: medium · Ticket: #376 · Issue: none

`kachel/clipboard` keeps a text "recorded in full in bytes", but `Entry.text` holds "the first 1000 characters". A row can show the
first line and the lines of the first 1000 characters; the note "N lines" of a longer text counts only those. Nothing tells a program
that the text was cut, and `put` is the only way to get the whole text back to the clipboard.

    -- as it is
    text = first 1000 characters; the note counts the lines of those
    -- as it should be
    a flag `truncated` on `Entry`, or the text in full when a program asks for it (`entries()` is a source and must stay cheap)

## 137. An entry has no time of its copy, so a program stamps each new id itself
Kind: missing · Weight: low · Ticket: #376 · Issue: none

The row's note is "the time since the copy" ("2 min"). `Entry` has `id`, `kind`, `size`, `text`, `width`, `height` and `preview`, and no
time. The clipboard stamps the ids it sees with `time.current()` in a `shell.on_change` over `entries()`, and an entry that was there
at the start gets the start's time. An entry copied while the shell was not watching cannot be dated.

    -- as it is
    a watch over the ids, a `state` of (id, Time) pairs, and the start's time for the entries that were there
    -- as it should be
    `Entry` carries the time it was recorded (`copied: Time`), as `size` carries the bytes

## 138. The limit of 100 entries applies to the entries of a fake before `main` sets its limits, so a fake keeps only its newest 100
Kind: awkward · Weight: low · Ticket: #376 · Issue: none

The guide says: "A hot reload brings the defaults back, but nothing is dropped until the next copy or `set_limits`, so a program that
sets larger limits at its start loses nothing." The program sets its limits in `main`, but the entries of `--fake clipboard=FILE` are
recorded when the run starts, before `main` runs. A fake with 200 entries therefore keeps 100. The test `tests/clipboard-scale.sh` works
around it by giving the rest as events. On a display the history starts with the selection only, so the loss does not happen there.

    -- as it is
    --fake clipboard with 200 entries: 100 kept (the default limit), before `set_limits` in `main`
    -- as it should be
    the fake's entries are trimmed by the limits the program sets at its start, or the guide says that the fake's entries are read at the
    start with the default limits

## 139. A focused search field keeps Home, End and Delete for its text, so a list under it takes the arrows only
Kind: awkward · Weight: low · Ticket: #376 · Issue: none

`kachel doc guide surfaces`, "Text fields": a focused field takes the text keys, BackSpace and Delete, Left and Right, Home and End,
and Return goes to `on_submit`. The panel's keys therefore get Up and Down, Escape, Tab and Ctrl-letters, not Home, End or Delete.
The order names Delete as a way to delete an entry and does not name Home and End. The clipboard deletes with Ctrl-d and Delete (which
works after a click on the body, whose focus is not the field), and it moves the choice with the arrows only, which the scale test
checks.

    -- as it is
    a `Delete` key in the list reaches `on_key` only when no field has the focus
    -- as it should be
    the guide says which keys a field takes before an `on_key` of its ancestors, and whether a focused field can pass one on (it cannot
    today), so that a list can be written with a search field over it

## 140. A list row is a name and a note, so a row with a thumbnail, several lines and buttons cannot use `parts.List` or `parts.RowItem`
Kind: awkward · Weight: medium · Ticket: #376 · Issue: none

`parts/list.kl` gives `RowItem` a `name` and a `note` only. The clipboard rows need a thumbnail of 48 px, up to five lines for the
chosen text, a pin mark and two buttons on the chosen row, and a cursor pill that glides over rows of different heights. So the
clipboard has its own row, its own pill and its own dot (a copy of `RowItem`'s). A row that takes a content element would let the list
serve both.

    -- as it is
    RowItem { id, name, note, chosen, on_click, line, wait }   -- text only
    -- as it should be
    RowItem takes `content` (an element for the name), and `List` takes row heights, so that the pill can glide over them

## 141. A `let` in a component body is read once, and only element props and the selectors of `if` and `for` follow a state
Kind: docs · Weight: medium · Ticket: #376 · Issue: none

`kachel doc guide language`, "Every element prop is a binding: re-evaluated when what it reads changes": the guide does not say that a
`let` in a component body is evaluated once per instance. The first version of the clipboard body computed its list and its count in
`let`s: the search filtered the field and not the list, and the "no match" text never came. The fix is to call functions in the props
and in the selectors: `if len(listed) == 0`, `for i in range(0, len(window())) key window()[i].id`. The shell's own `Control` has
`let wait = enter_wait()`, which is right only because it is read once on purpose.

    -- as it is
    let count = len(listed)      -- read once; a change of `listed` does not reach it
    -- as it should be
    the guide says that a `let` in a component is read when the component is made, and that a binding must be a prop, an `if` or a `for`

## 142. A text is one line, and the height of a line is in no guide and no theme
Kind: missing · Weight: low · Ticket: #376 · Issue: none

A chosen clipboard text shows up to five lines, each a `Text`, and the row's height is the lines times a line height. The line height
of the 13 px bundled font is not in the guides, so `theme.sizes.clip_line` (18 px) was set by measuring the tree. A text that is taller
than that would overlap the next row, and nothing warns about it.

    -- as it is
    Text per line; the height of a line measured by hand (18 px for 13 px text)
    -- as it should be
    a `Text` with `lines` and its height, or the guide says the line height of a font at a size

## 143. A floating surface under a bar that covers its whole output is placed from the output's top, so it must be moved down by the bar
Kind: awkward · Weight: low · Ticket: #376 · Issue: none

`parts/floating.kl`'s `Under` places the panel at `float_gap` from the top of its output. The shell's bars cover the whole output (the
stage and the short display need that), so a floating surface under the bar would lie over it. The fix is a `top` parameter of
`Floating` (a shared change, named in the report; the default is 0 px, so the gallery is unchanged). `Panel` has no offset of its own.

    -- as it is
    Panel { position = TopCenter, margin = 8px }   -- from the output's top
    -- as it should be
    a margin that the bar's height counts in, or a `Panel` that is placed relative to its bar

## 144. The clipboard guide sends the reader to `examples/bar` for the panel, and its search rule is given only there
Kind: docs · Weight: low · Ticket: #376 · Issue: none

`kachel doc kachel/clipboard`, "A history to choose from": the panel is "the sample bar (`examples/bar`, `clip.kl`)", and the search rule
("every word occurs in its text, case folded; a picture matches by the words `picture WIDTHxHEIGHT`") is stated for that sample. A
reader of the binary has no rule to copy, so the clipboard's search is its own rule (`clipboard/rules.kl`, `matches`). The pin, the
delete-all question and the Escape rules are not in the guide at all; the order names them.

    -- as it is
    "the sample bar (`examples/bar`, `clip.kl`) shows the history as a panel"
    -- as it should be
    the search rule and the keys of a history panel in the guide itself, as `calls` gives its offers

## 145. The history's limit trims pinned entries too, so a pin lasts while its entry is among the newest 200
Kind: missing · Weight: low · Ticket: #376 · Issue: none

`set_limits` trims "the oldest entries first", and a pinned entry is an entry like the others. The clipboard sets 200 entries, so a pin
on an entry that becomes the 201st oldest is lost: the watch drops the id, and the pin goes with it. The package has no way to keep an
entry (a "pinned" flag, or a limit that skips some entries).

    -- as it is
    set_limits({entries = 200, ...}) removes the oldest, pinned or not
    -- as it should be
    an entry that a program keeps (a `keep` flag, or a limit that counts the others only)

## 146. The services guide does not say what rights `fs.write` gives a file, so a private file cannot be asked for
Kind: docs · Weight: low · Ticket: #376 · Issue: none

`kachel doc guide services`, "Files": `fs.write` "replaces the file without leaving half of it", and says nothing of the file's mode. The
order asks for pinned texts to be "readable only by the user if that can be done". No guide says whether it can be done, and no call
sets a mode. This is why the clipboard keeps no file at all (see 135).

    -- as it is
    fs.write(path, text, callback)   -- the mode of the file is not named
    -- as it should be
    the guide names the mode of a new file, and whether a program may ask for another one (such as 0600)

## 105. The fake D-Bus does not route a call from a unique sender name, so an item that registers that way is not found
Kind: tooling · Weight: medium · Ticket: #374 · Issue: none

A `call` event in `--fake dbus=FILE` with `sender` set to a unique name (`:1.3`) never reaches the fake service, and `GetNameOwner`
to a name that no fake answers gets no reply. The shell then cannot read the item. The tray tests register items with the
well-known name as `sender` (`org.kde.StatusNotifierItem-103-1`), which works, but the guide does not say so.

    -- as it is
    a call from sender ":1.3" is silently dropped; the item never appears
    -- as it should be
    the guide says that the fake routes by well-known name, or the fake answers `GetNameOwner` for declared services

## 106. A `stop` event of the fake removes no item, because it emits no NameOwnerChanged
Kind: tooling · Weight: medium · Ticket: #374 · Issue: none

`{"stop": NAME}` makes the service unreachable, but the fake bus does not send `NameOwnerChanged`, so the shell keeps the item
on the bar. An item that goes away in a real session announces it on the bus. The tests get the removal through a `signal`
event of `NameOwnerChanged` from a declared `org.freedesktop.DBus` service, which the guide does not show.

    -- as it is
    stop NAME leaves the item on the bar
    -- as it should be
    `stop` emits NameOwnerChanged for the name, or the guide shows the signal form of a removal

## 107. A `set` event and a property change do not reach the shell's item state
Kind: tooling · Weight: medium · Ticket: #374 · Issue: none

A `set` event that changes `Status` to `NeedsAttention` after registration has no effect on the item the shell shows. The only
way to test the attention dot is to register the item already in that state (`Status` in the fake file at start).

    -- as it is
    {"set": {... "name": "Status", "value": "NeedsAttention"}} leaves the item "Active"
    -- as it should be
    a change of a property reaches the item, or the guide says that a property is read once, at registration

## 108. `insp wait` and `clock.advance settle=true` run the fake timeline on, so a test must keep its events after its checks
Kind: docs · Weight: medium · Ticket: #374 · Issue: none

A click on an item sends its D-Bus call only after the clock has moved (the activation token path), so a test needs
`insp wait` after the click. But `wait` and `settle` advance the fake clock, and every later event of the fake's timeline
runs in that time. A timeline with a removal at 1.3 s removed the item during a check that was meant for 0.2 s. The guide of
the inspector does not say that `wait` moves the fake clock.

    -- as it is
    wait and settle move the clock, and the guide does not say so
    -- as it should be
    the inspector guide says that `wait` and `settle` advance the fake clock (and the fake timelines with it)

## 109. The tray guide sends the reader to `examples/bar/tray.kl`, which a reader of the guide cannot follow
Kind: docs · Weight: low · Ticket: #374 · Issue: none

`kachel doc guide tray` points to `examples/bar/tray.kl` for the sample. The tray belongs to the shell `prompt` in this
ticket, so the sample is not where the reader needs to look.

    -- as it is
    see examples/bar/tray.kl
    -- as it should be
    the guide names a sample that the tray guide's own examples build, or the sample's path is kept current

## 110. A panel command that opens another panel cannot read the panel list, so it needs a helper that reads none of it
Kind: awkward · Weight: medium · Ticket: #374 · Issue: none

A panel's `command` that calls `open_on` reads the `entries` list through the entry lookup. When the tray's entries are in
`entries`, the package has a cycle, and `kachel check` reports `E0204` (cyclic initialization) with the chain of names,
not the fix. The tray works around it with a helper (`switch_to`) that reads no entry, and its entries have a no-op
`on_open`. The rule behind this is in no guide.

    -- as it is
    E0204 cyclic initialization, without the reason that a command reads the entry list
    -- as it should be
    the guide (or the error) says that a panel's command must not reach its own entry list, with the helper that avoids it

## 111. The painted position of a gliding node is not in the tree's layout bounds, so a centring check needs `painted_of`
Kind: docs · Weight: medium · Ticket: #374 · Issue: none

A panel frame glides in with a motion on `x`, so `tree` and `centre_of` report where it lays out, not where it is painted.
A check of "the menu is centred under its icon" read 18 px off until the frame had come to rest, and read the cursor of the
menu (a node with an id) instead. The inspector guide names `find` and `tree` and does not say which of the two positions
each one gives.

    -- as it is
    tree gives the layout bounds; the painted position is hidden in the JSON
    -- as it should be
    the guide names the painted position and says when a motion has ended

## 112. `--json tree` puts a node's `id` after its children, so a tool that reads the first match of an `id` reads the wrong box
Kind: tooling · Weight: low · Ticket: #374 · Issue: none

In the JSON of `tree`, the `id` of a node with children comes after the children, so a text search for `"id":"x"` finds the
id of a child first. `find --json` gives the path and is the reliable form. The test helpers in `tests/lib.sh` use `find`.

    -- as it is
    `--json tree` with `grep` gives the wrong bounds for a node with children
    -- as it should be
    the JSON of `tree` gives the id before the children, or the guide says to read ids with `find`

## 113. A row that is wider than its frame clips its last key without any warning
Kind: awkward · Weight: low · Ticket: #374 · Issue: none

The key line of the menu needs about 285 px, and the frame gave 212 px. The Row clipped "Esc back" to "Es" and "? keys" to
"? ke" without a check, a warning or a `tree` entry that says it overflows. The screenshot showed it, the tree did not.

    -- as it is
    clipped text, no warning, and the tree reports the box size only
    -- as it should be
    `kachel check` or the tree says when a child is wider than its parent's inner width

## 114. A run with no D-Bus fake prints a warning once a shell asks for the tray, so the no-niri test had to get a fake
Kind: awkward · Weight: low · Ticket: #374 · Issue: none

`sni.start()` asks for D-Bus at start, and with no `--fake dbus` and no `--real dbus` the run prints
`warning[W0021]: dbus: no D-Bus connection`. The correct warning, but the no-niri test (which expects no stderr) now needs a
D-Bus fake with no visible item. Any test of a shell that starts the tray has this.

    -- as it is
    W0021 on every run of a shell that calls `sni.start()` without a fake
    -- as it should be
    the tray's start is quiet when the bus is missing and the shell has no item to show, or the guide says so

## 115. `pgrep` is not installed in the environment, so a process search needs `ps -eo`
Kind: tooling · Weight: low · Ticket: #374 · Issue: none

`pgrep` and `pkill` answer "command not found" in the worktree's shell. `ps -eo pid,args | grep` works, and the tests
stop their shells with the pid of the run. The environment notes do not list the tools that exist.

    -- as it is
    pgrep: command not found
    -- as it should be
    the environment notes list the process tools that exist

## 120. `kachel/media` has no shuffle and no repeat, so the panel leaves out the two buttons that MPRIS has
Kind: missing · Weight: medium · Ticket: #375 · Issue: none

The order asks for shuffle and repeat "where the player can". `kachel doc kachel/media` and `kachel doc guide media` name
play, next, previous and seek, and no way to read or set `Shuffle` or `LoopStatus`, and no call does. The panel has no buttons
for them.

    -- as it is
    toggle, next, previous, seek; no shuffle, no repeat
    -- as it should be
    shuffle and repeat as actions with a mark each (`can_shuffle`, `can_repeat`), or the guide says the service has neither

## 121. The media and D-Bus guides send the reader to files of the repository
Kind: docs · Weight: low · Ticket: #375 · Issue: none

`kachel doc kachel/media` says the limits of covers are in `docs/guides/media.md`, and `kachel doc guide dbus` names the golden
case `inspect/bar_media` for a fake player. Neither path is in the binary's documentation of the package; a reader of the
binary cannot follow them.

    -- as it is
    "(the limits and the cache: docs/guides/media.md)"; "(the golden case `inspect/bar_media`)"
    -- as it should be
    the limits written in the guide itself, and the fake player of the guide written out as a `fake=dbus` block

## 122. `players()` is empty right after `start()`, and no guide says that the players come later
Kind: docs · Weight: low · Ticket: #375 · Issue: none

`media.start()` takes in the players "that are on the bus", but the names and the properties are read after the call. A program
that reads `players()` in `main` sees none; with a fake of one player it printed `0` and then `none`, and one read after 300 ms
of `time.after` gave the player. The bar follows the change, so the module appears later, but the guide does not say this.

    -- as it is
    media.start(); print(len(media.players()))     -- 0
    -- as it should be
    the guide says that the list fills once the reads are answered, and that a binding or `shell.on_change` sees the change

## 123. A headless run that starts `kachel/media` prints `W0021` unless it has a D-Bus fake, and the guide does not say so
Kind: docs · Weight: medium · Ticket: #375 · Issue: none

The bar of the prompt starts the media service in every run. A headless run without `--fake dbus` prints
`warning[W0021]: dbus: no D-Bus connection: run with --real dbus or with --fake dbus=FILE`, which is right for a program that uses
the bus, but the media guide does not say that its headless run needs a fake. The test of the bar without niri expected an empty
stderr, so it now gives an empty fake bus (`fakes/no-services.json`).

    -- as it is
    a headless run of a shell with the media module: W0021 on stderr, no text about it in `media`
    -- as it should be
    the media guide says that a headless run gives the players of a `--fake dbus` file (an empty one lists none), as the dbus guide does

## 124. The dbus guide names the types of values but not how a fake writes a dictionary, so the form was found by trial
Kind: docs · Weight: medium · Ticket: #375 · Issue: none

`kachel doc guide dbus`, "Values", names `Dict(key, value, entries)` and `Array(signature, values)`; the fake file takes them "as
`json.encode` tags them", and `{"Str": "x"}` is shown. The form of a dictionary in the file (`Metadata` of a player, `a{sv}`) and of
a variant in it is not shown. The fake that worked is `{"Dict": ["s", "v", [[{"Str": "xesam:title"}, {"Variant": {"Str": "Song"}}]]]}`,
and the `Array` of strings `{"Array": ["s", [{"Str": "Band"}]]}`. Without the names of MPRIS's properties (which the guide leaves to the
service) a fake player is a guess.

    -- as it is
    "Values are written as json.encode tags them: {"Str": "x"}, {"Int32": 4}"
    -- as it should be
    one example of each container in the fake file: a dictionary of variants, an array of strings, and an int64

## 125. `wait` answers while a repeating timer of the place runs, so a test cannot show that a timer is off with it
Kind: docs · Weight: medium · Ticket: #375 · Issue: none

`kachel doc guide inspector`: `wait` answers once "no timer of the program is due within a frame", and E0035 when "a repeating
timer ... keeps the shell busy". The place of a playing player is read on a 500 ms grid (`kachel doc kachel/media`), and with the
panel open and the player playing, `wait` answered `{"waited": 16}` while the place moved (`clock.advance by=2000` changed
`0:43` to `0:45`). So `wait` does not show the timer. The test (tests/media-timers.sh) counts the frames that the stage presents
instead: with the clock moved on, a closed panel and a paused player present none.

    -- as it is
    wait answers at once with a timer of 500 ms that is not due in the frame
    -- as it should be
    the inspector guide says that a timer is busy when it repeats, or it lists the timers that run (their period and owner)

## 126. A list that the program moves cannot use `in_view`, since its cursor glides by a translation (not tried)
Kind: missing · Weight: low · Ticket: #375 · Issue: none

The surfaces guide: "`in_view = true` ... the element ... its place in the content of its innermost `Scroll` ... changed" scrolls
the element into view. The cursor of a managed list (`parts.List`) moves by `translate_y` with a glide, and its place in the content
does not change. The guide does not say whether a translation counts. The media list shows a window of three rows centred on the
focus instead (`window_start` in media/media.kl). Not tried: a `Scroll` with `in_view` on the focused row.

    -- as it is
    a managed list's `Scroll` stays where it was, so the focused row can leave the view
    -- as it should be
    the guide says whether `in_view` follows an element that glides by `translate_y`, or a `Scroll` can be moved to an element by the program

## 127. A fake D-Bus answers `SetPosition` without a `Seeked` signal, so the place of a track stays where it was after a seek
Kind: tooling · Weight: low · Ticket: #375 · Issue: none

The real players announce a seek with `Seeked`, and kachel watches it (`DbusWatch` in `--fake-log`). The fake answers the call with
nothing and sends no signal, so a test that seeks and reads the place gets the old place. The keyboard test checks the direction of a
jump against the place of the last `SetPosition`, and the fake needs a scripted `signal` event to show the new place.

    -- as it is
    a `SetPosition` of a fake player changes nothing that a read shows
    -- as it should be
    the fake sends the `Seeked` signal of a `SetPosition` or `Seek` unless the file says otherwise, or the dbus guide says it does not

## 90. Home and End cannot move the list, as the field takes them before the list sees them
Kind: missing · Weight: medium · Ticket: #366 · Issue: none

The order asks Home and End to go to the first and the last entry while the field is empty. The surfaces guide ("Text fields")
says the keys a focused field takes come before any `on_key`, and Home and End are among them, also on an empty text. So the
launcher's `on_key` never sees them. No guide says that a field passes a key on when its text is empty.

    -- as it is
    Home and End move the cursor of the field, also when the field is empty
    -- as it should be
    a field that is empty passes Home and End on, or a prop of `TextField` says which keys it takes

## 91. Withdrawn: a picture of a surface shows the margin around a frame as transparent
Kind: docs · Weight: low · Ticket: #366 · Issue: none

The title of a frame seemed to lose its upper part in `pictures/366/3-rest.png`. It is drawn whole: the half above the line
lies over the transparent margin of the surface, and a viewer that drops the transparency hides it. Nothing to change in the
frame; look at such a picture over a grey ground.

## 92. A fake of the files hides the pictures too, and a picture that is there is reported as a missing file
Kind: docs · Weight: medium · Ticket: #366 · Issue: none

`--fake fs=DIR` gives the files of `DIR` as `/` (`kachel doc guide services`, "Files"). The same fake is used to read a picture:
with it, an icon that is in `KACHEL_ICON_DIRS` is read from `DIR`, and the run warns `W0017 cannot show the image ...: the file is
missing`. The file is there. The tools and services guides do not say that pictures follow the fake.

    -- as it is
    a run with `--fake fs` shows no picture of a file outside `DIR`, and the warning says the file is missing
    -- as it should be
    the guide says that `--fake fs` covers the pictures too, and the warning names the fake when it is the reason

## 93. Without niri a start answers Ok and starts nothing, so the launcher counts a start that did not happen
Kind: bug · Weight: high · Ticket: #366 · Issue: #407

The order asks that the launcher still starts programs without niri. `apps.start` goes through `niri.spawn` only (`kachel doc guide
apps`, "Starting a program"). Without niri `niri.spawn` does nothing, with the warning of a missing backend (`kachel doc kachel/niri`),
and `apps.start` answers `Ok(())`. The `App` record has no command line, and `kachel/niri` has no question whether niri is
connected, so the launcher cannot start the program another way or tell that niri is missing. A detour exists (`std/proc` with
`setsid -f gtk-launch ID`, which outlives the shell), but it adds a tool that the shell does not have, and it is the user's
decision. The launcher counts such a start, which is wrong; `tests/launcher-no-niri.sh` checks only the list and the close.

    -- as it is
    apps.start("gimp", terminal) answers Ok(()) without niri, and nothing runs
    -- as it should be
    apps.start answers Err when there is no connection to niri, or starting works without niri, and `kachel/niri` says
    whether it is connected

## 94. The terminal of a program with `Terminal=true` is a literal, as nothing gives the user's terminal
Kind: missing · Weight: medium · Ticket: #366 · Issue: none

`apps.start(id, terminal)` needs the argv of the terminal (`kachel doc guide apps`). No guide gives the user's terminal, the
variable `TERMINAL`, or a setting of a program, so `launcher/launcher.kl` uses `["foot"]`. On another machine htop opens in foot.

    -- as it is
    let terminal = ["foot"]
    -- as it should be
    the terminal of the user, from `$TERMINAL` or from the settings of the shell (`kachel doc kachel/settings`)

## 95. The apps guide sends the reader to `examples/bar/launcher.kl` and `examples/bar/uses/uses.kl`, files of the repository
Kind: docs · Weight: low · Ticket: #366 · Issue: none

"`examples/bar/launcher.kl` is the launcher of the sample bar ... `examples/bar/uses/uses.kl` counts how often an entry was
chosen". A reader of the binary has no such files, and the counting of the uses is not in the guide's text. Not opened, as the
rules say.

    -- as it is
    the guide names two files of the repository for the launcher and its counts
    -- as it should be
    the guide says how the counts are kept, or a `kachel doc` example shows it

## 96. A time cannot be kept as a time: `Time` is not serde and has no number form
Kind: awkward · Weight: low · Ticket: #366 · Issue: none

The counts need the time of the last use across runs. `std/time` gives `current`, `between`, `plus` and `format`, and `Time`
is not one of the serde types (`kachel doc guide services`). The launcher keeps whole seconds: `time.format(t, "%s")` read with
`str.parse_int` (`launcher/launcher.kl`, `now_secs`). A conversion of `Time` to an int and back would be plain.

    -- as it is
    str.parse_int(time.format(time.current(), "%s"))
    -- as it should be
    time.seconds(t): int and a way back, or `Time` in the serde types

## 97. A text with the matched letters in the accent cannot be cut with an ellipsis
Kind: awkward · Weight: low · Ticket: #366 · Issue: none

A `Text` ends a cut line in "…" (`kachel doc guide styles`). A name that is drawn letter by letter, to colour the matched ones,
is a Row of Texts, and a Row cuts nothing. So `launcher/rank.kl` (`fit`) cuts the title to a count of characters before it
marks them, which is close to the font's width but not exact.

    -- as it is
    a Row of one Text per character, without a cut
    -- as it should be
    a text with runs of colour that is cut like a `Text`

## 98. A component that holds only a Panel takes the gap of the row it is in, so the prompt moved 12 px
Kind: awkward · Weight: low · Ticket: #366 · Issue: none

The bar's row has `gap = bar_gap`. The launcher's surface was a `Column` holding a `Floating` (a Panel) and was one child of that
row: the Panel takes no room (`kachel doc guide surfaces`, "Panels"), but the Column still took a gap, and the prompt moved from
14 px to 26 px (the test `bar-look` failed). The surface now sits inside the prompt's box, which has no gap.

    -- as it is
    a Column that holds only a Panel is a child of a row with a gap
    -- as it should be
    a component that holds only a Panel takes neither room nor a gap, as the Panel does

## 99. A fake icon theme needs an `index.theme`, which the icons guide does not say
Kind: docs · Weight: low · Ticket: #366 · Issue: none

The icons guide says a theme is searched in the directories of `KACHEL_ICON_DIRS`. A `hicolor` directory with `18x18/apps/firefox.png`
alone gives `None` from `icons.find`. With an `index.theme` that names `Directories=18x18/apps` it finds the file. The guide does
not say that the index is needed.

    -- as it is
    icons.find("firefox", 18, 1.0) is None for a hicolor directory without an index
    -- as it should be
    the guide says that a theme needs its `index.theme`, with the directories it lists

## 100. A record has no optional field, so a shared list takes functions for the icon and the marks of its rows
Kind: awkward · Weight: low · Ticket: #366 · Issue: none

`parts.List` takes its rows as records `{id, name, note}`. The launcher needs an icon and marks per row, and the other callers
of `List` (the gallery, the control center) have no such fields. A record that has them and may leave them out does not exist,
so `List` takes the functions `icon_of(i)` and `marks_of(i)` with defaults. This works, but the rows of a list cannot carry
their own decoration.

    -- as it is
    parts.List { items = rows, icon_of = fn(i) ... end, marks_of = fn(i) ... end }
    -- as it should be
    a record field that may be left out (a default in the type), so the rows carry their icon and marks

## 150. A headless run logs `niri.spawn` and `lock.start` and starts no program, and no guide says so
Kind: docs · Weight: medium · Ticket: #378 · Issue: none

The session menu starts the lock and log out through the compositor. The tests have to run them without a compositor, and the fake
niri is the only place for that. `kachel doc guide services` and `guide tools` list the fake's actions by example (`FocusWorkspace`),
and do not name `Spawn`; neither says whether the fake runs the program. Tried: the fake log gets `{"Spawn":{"command":["kachel","lock","--","lock"]}}`
for `lock.start("lock")`, and no process starts.

    -- as it is
    the fake log lists the actions by example; whether a spawn runs is not said
    -- as it should be
    the guide names the `Spawn` line of the fake log and says that a fake niri starts no program

## 151. `kachel/niri` has no action that ends the session, so log out spawns the niri command line
Kind: missing · Weight: medium · Ticket: #378 · Issue: none

"Log out" is a row of the session menu. `kachel/niri` has focus, spawn, `power_off_monitors` and `change_monitor`, and no quit;
`kachel/power` has no logout step (its `Step` is Suspend, Hibernate, Restart and PowerOff). The menu spawns
`niri msg action quit --skip-confirmation` through `niri.spawn`, which is a command line of niri and not of Kachel.

    -- as it is
    niri.spawn(["niri", "msg", "action", "quit", "--skip-confirmation"])
    -- as it should be
    a logout action in `kachel/niri` (or a step of `kachel/power`), with its refusal as a result

## 152. `parts.Floating` takes no `on_key`, so a floating surface cannot take the keys it shows
Kind: missing · Weight: medium · Ticket: #378 · Issue: none

The session menu reads its arrows, letters and Enter on its own surface. A `Panel` takes `on_key` at its root, where a key with
nothing focused starts (`kachel doc guide surfaces`, Keyboard). `Floating` built the panel without that prop, so the menu had no
place for its keys. Added `on_key = fn(k) false end` to `Floating` (a default, so the other users are the same); named in the report.

    -- as it is
    Floating { id, title, spot, keyboard, on_dismiss, body }    -- no key handler
    -- as it should be
    Floating passes on its keys, as the panel does

## 153. A dialog cannot start with a button focused, so "focus on cancel" is not expressible with `parts.Dialog`
Kind: awkward · Weight: medium · Ticket: #378 · Issue: none

The question of a row that asks first has its focus on cancel when it opens, Enter answers cancel, and Left or Right choose the
row. `parts.Dialog` shows a focus only after Tab, Enter or Space (`kachel doc guide surfaces`, Focus); the dialog has no prop for
the focused button, and `autofocus` is for a `TextField` only. The menu draws its own two buttons (`session/menu.kl`).

    -- as it is
    Tab is the only way to a button's focus; the first button is the accent, whether it has the focus or not
    -- as it should be
    a `focus` prop on `Dialog`, or a way to give a focusable element the focus at its start

## 154. The title of a frame looked cut at its top in the gallery and in the session menu, which was a misreading of the picture
Kind: docs · Weight: low · Ticket: #378 · Issue: none

First entry said `bug`, and it is no bug. The screenshot is a PNG with a transparent margin, and the frame's title is light text; it was
looked at on white, so the top of the letters was not visible and looked cut. The tree is as the frame's comment says: the row is one
line high (`[54.0,24.0 46.0x1.0]`) and the 17 px text stands in it (`[58.0,16.0 38.0x17.0]`), drawn whole on the dark ground. The
misunderstanding lies with the writer, who read the picture on white; Kachel is not at fault. Pictures: `.agent-notes/m18/pictures/378/gallery-floating-title.png`
and `session-menu.png`; read them on the ground colour of the theme, not on white.

    -- as it is
    a screenshot with a transparent margin is read on white, and a light title on it looks cut
    -- as it should be
    the docs or the picture tool say that a screenshot has a transparent margin, so the ground shows in the colour of the theme

## 155. `parts.Field` could not show a secret, a width of its own, a fading prompt or a shake
Kind: missing · Weight: low · Ticket: #378 · Issue: none

The lock screen needs a field of 300 px, with its text as dots, a prompt that breathes while a check runs, and a shake on a
refusal. `Field` had a fixed width and no secret text, and its prompt and its row had no motion. Added `width`, `secret`,
`prompt_opacity` and `shift` as defaulted props, and an id `{id}-pill` on the row; the defaults keep the look of every other user.

    -- as it is
    Field({id, text, placeholder, prompt, on_change, on_submit, autofocus})
    -- as it should be
    the props of the field that a surface needs, as the ones of `TextField` are passed on

## 156. A panel's size follows its longest text, so a long refusal makes the session menu as wide as the text
Kind: awkward · Weight: medium · Ticket: #378 · Issue: none

A refusal of logind of 170 characters made the menu 1673 px wide on a 1920 px output: a panel is "as large as its content
(max-content)" (`kachel doc guide surfaces`), and the text is not cut without a width. The styles guide says a line is cut at its
`width` or `max_width` with "…", which works once the text has a width (`width = list_width` on the note; picture
picture `.agent-notes/m18/pictures/378/session-long-note.png`). Nothing in the surfaces guide says that a long text widens a
floating surface.

    -- as it is
    a text without a width widens the panel to its whole text
    -- as it should be
    the surfaces guide says that a panel's text is cut at a width the author sets, or wraps, with an example

## 157. The keyboard guide says nothing is read without a follower, and a handler read gives the light anyway
Kind: docs · Weight: low · Ticket: #378 · Issue: none

`kachel doc kachel/keyboard`: the light is "polled only while a binding or `shell.on_change` follows it; nothing is read otherwise".
The lock reads `keyboard.caps_lock()` in its refusal handler, with no binding following it, and gets `Some(true)` under
`--fake keyboard=FILE`. The guide does not say what such a one-off read gives, or that it is allowed.

    -- as it is
    "nothing is read otherwise"
    -- as it should be
    the guide says that a call in a handler reads the light now, and what it returns

## 158. A shell that asks a service without a bus prints a warning on every headless start
Kind: awkward · Weight: medium · Ticket: #378 · Issue: none

`power.start()` and `dbus.on_signal` in `main` ask the bus. Without `--fake dbus=FILE` or `--real dbus`, each headless run prints
`warning[W0021]: dbus: no D-Bus connection`. The test `bar-no-niri` has to be given a fake bus to stay quiet, and a program cannot
say quietly that a service is absent. `kachel doc guide power` says the values are empty without UPower, and does not say that
the warning comes.

    -- as it is
    a warning on stderr for an absent bus in a headless run
    -- as it should be
    the warning is for a run that asks for a bus, or the guide says that a headless run without a bus prints it

## 159. The lock guide sends the reader to `examples/bar` for the session, the lock and the sleep package
Kind: docs · Weight: medium · Ticket: #378 · Issue: none

`kachel doc guide lock` names `examples/bar/session/session.kl`, the lock in `examples/bar/lock` and `examples/bar/sleep/sleep.kl`
for the locking and for the sleep delay. From the binary alone, the sleep delay had to be written from the guide's own text: its
signal, its `Inhibit` with "delay", and the release at `LockedHint`. The sample's code was not read.

    -- as it is
    the guide's explanation points to the sample bar for the code
    -- as it should be
    the guide has the package, or its reference in the guide, for someone who has only the binary

## 160. The dbus guide's example answers `Fd(0)` and prints "delay held", while its text says `dbus.hold` refuses `Fd(0)`
Kind: docs · Weight: medium · Ticket: #378 · Issue: none

`kachel doc guide dbus`, "Holding a descriptor": `dbus.hold` "returns false ... for `Fd(0)`", but the example's fake answers
`{"Fd": 0}`, and its output block says "delay held" and "released". Run as written, it prints `delay held` and logs one
`DbusHoldFd`. The sleep package uses `{"Fd": 9}` in its fake, and that one is held.

    -- as it is
    the text says Fd(0) is refused by hold; the example holds it
    -- as it should be
    the example uses another descriptor, or its output says "no descriptor"

## 161. The lock's check runs on a fake clock only with `--fake time=FILE`, which the lock's fake line does not name
Kind: docs · Weight: low · Ticket: #378 · Issue: none

`kachel doc guide lock` gives `kachel lock DIR --headless --fake lock=FILE` and says the check's time is on "the fake clock
(optional)". Without `--fake time=FILE` the inspector's `clock.advance` answers E0014, so a test cannot pass the delay of a check.
With the clock file it works.

    -- as it is
    --fake lock=FILE, and "the fake clock" without its flag
    -- as it should be
    the headless line names `--fake time=FILE` as well

## 162. `on_right_click` is tied to elements with `on_click`, but a `Box` with only `on_right_click` works
Kind: docs · Weight: low · Ticket: #378 · Issue: none

`kachel doc guide surfaces`, "Other buttons and the wheel": "`on_right_click` and `on_middle_click` are props of the elements that
take `on_click`". The bar's prompt is a `Box` with `on_right_click` and no `on_click`, and a right click opens the menu (the test
`session-menu`). The guide does not say whether that is meant.

    -- as it is
    the props belong to elements that take on_click
    -- as it should be
    the guide says whether a right click needs an on_click

## 163. The lock guide does not name the words of a refused password
Kind: docs · Weight: low · Ticket: #378 · Issue: none

`lock.check` answers "`Err(text)` for a refusal", and the screen shows that text under the field. The guide gives no text for a
wrong password, so the words a user will see ("wrong password" in the fake) are not known from the guide. The screen shows the text
as it comes, and the reason for Caps Lock is the program's own.

    -- as it is
    Err(text) with no example of the text
    -- as it should be
    the guide gives the words of a refused password, or says that they come from PAM

## 164. A power action that waits for logind shows nothing while it waits
Kind: missing · Weight: low · Ticket: #378 · Issue: none

`kachel/power`: "logind may ask the user, so the limit is a minute". The session menu keeps its rows after a press on suspend, restart
or power off, and nothing shows that the request is out. `kachel/power` has no busy state, and the menu has none of its own.

    -- as it is
    a press looks the same until logind answers, or fails after a minute
    -- as it should be
    a pending state of the action that a surface can show

## 165. The question of polkit has no icon, so a dialog cannot show the icon that the request names
Kind: missing · Weight: medium · Ticket: #380 · Issue: none

The order asks for the icon of what asks, and `kachel doc kachel/polkit` gives the fields of a `Question`: `id`, `message`,
`action`, `program`, `user`, `users`, `step`, `error`, `note`, `busy` and `waiting`. The icon name that polkit sends with
`BeginAuthentication` is not among them, and the guide does not say it is dropped. The dialog shows the message and the
program's name instead.

    -- as it is
    Question has no icon: the icon name of BeginAuthentication is not kept
    -- as it should be
    Question has an `icon` field (the name, "" for none), and the polkit guide says how to show it with `icons.find`

## 166. A text field cannot be locked, and an edit that `on_change` refuses still shows in the field
Kind: missing · Weight: medium · Ticket: #380 · Issue: none

While the helper checks a password the field must not take edits. `kachel doc guide surfaces` lists the props of a
`TextField`, and none makes it read-only or disabled. A `TextField` whose `on_change` ignores the edit still shows the
typed characters: with the program's text still "right" (five dots), typing "xx" made the field show two dots, and the
state kept "right". The dialog therefore takes the field away while the helper checks, and shows "checking" in its place.

    -- as it is
    TextField { text = typed, on_change = fn(t) if busy then () else typed = t end }   -- the edit still shows
    -- as it should be
    TextField { ..., disabled = true }   -- or: the field shows what the program's text says while disabled

## 167. `wait` answers before a call from the bus has reached the shell, so a test cannot read the answer of a fake `after_ms` call at once
Kind: docs · Weight: medium · Ticket: #380 · Issue: none

`kachel doc guide inspector` says `wait` answers when "no surface's motion runs, no picture or its colors are read, and no
timer of the program is due within a frame". A call from the bus (the fake's `after_ms` event, and the helper's answer after
it) is none of these: after `clock.advance` and `wait`, the question of polkit was not yet in the tree, and it came a moment
later. Every test that reads the dialog has to poll for it.

    -- as it is
    clock.advance by=1500; wait   -- the question is not in the tree yet
    -- as it should be
    `wait` also waits for the bus calls that are due, or the guide says that a bus call is not awaited by `wait`, and how a
    test reads it then

## 168. Which D-Bus error means "another agent is registered" is not documented
Kind: docs · Weight: low · Ticket: #380 · Issue: none

`kachel doc kachel/polkit` names `OtherAgent` as the kind of a problem for another agent of the session. It does not say which
answer of polkit gives it. A fake that answers `RegisterAuthenticationAgent` with `org.freedesktop.PolicyKit1.Error.Failed` and
the message "An authentication agent already exists for the given subject" gives `OtherAgent`: the mapping follows the message,
or the name, and neither is written down.

    -- as it is
    problem(): OtherAgent   -- another agent of the session is registered already
    -- as it should be
    the guide lists the polkit answer that gives OtherAgent (its error name and message), so that a fake can make it

## 169. A second agent is told once, but the shell cannot try to register again when that agent goes
Kind: missing · Weight: medium · Ticket: #380 · Issue: none

The order asks that the shell tries again when the other agent goes, "if the documentation has a way". `kachel doc guide
polkit` says `start()` is called once in `main`, and that a reload runs it again. Nothing says that the registration is
retried when polkit's other agent goes, and no call of the package retries it. Without a reload, a shell whose agent was
refused stays without the dialog until it is restarted.

    -- as it is
    start(): ()        -- registers once; a refusal stays until a reload
    -- as it should be
    the agent registers again when polkit's other agent goes (or start() has a retry, which the guide names)

## 170. Without a bus, the polkit start warns on stderr, so a part that needs a bus cannot stay silent
Kind: awkward · Weight: medium · Ticket: #380 · Issue: none

A headless run with no `--fake dbus` and no `--real dbus` answers every bus call with `W0021`. The polkit start makes the
register call at once, so `kachel run` prints `warning[W0021]: dbus: no D-Bus connection` on stderr, once. The order says a part
without its service shows no error. The package cannot ask whether there is a bus without calling it, so the warning stays
in every run that starts the shell without one. The existing test `bar-no-niri` asserts that the run prints nothing to stderr, so
it now gives the run a bus fake with no services (`fakes/no-services.json`), which answers silently.

    -- as it is
    warning[W0021]: dbus: no D-Bus connection: run with `--real dbus` or with `--fake dbus=FILE`   -- from polkit's start
    -- as it should be
    a way to ask whether polkit is on a bus, that does not warn, or a start that waits until a bus is there

## 171. The helper of polkit starts for each question as it arrives, though the guide says when a question is shown
Kind: bug · Weight: low · Ticket: #380 · Issue: #408

`kachel doc guide polkit` says: "The conversation opens when the question is shown, so the helper's prompt is there when the
user looks." With two questions that arrive together, the helper is started twice at once, and the second question is not
shown until the first is answered. The helper's log has two lines before any answer.

    -- as it is
    two BeginAuthentication calls: two helpers started at once; the second question is waiting
    -- as it should be
    the helper of a question starts when that question is shown (the first one), as the guide says

## 172. A text is one line, so a long message is cut with an ellipsis, and the dialog breaks it by hand
Kind: missing · Weight: medium · Ticket: #380 · Issue: none

`kachel doc guide styles` says a line wider than its box is cut and ends in "…". There is no way to let a `Text` take more
lines, so a message of a few sentences shows its first line only, and the rest is lost. The dialog breaks its message at the
spaces into lines of 44 characters (the face is monospace) and gives each line to a `Text`: `polkit/rules.kl`, `lines_of`. A
proportional face would need the width of the text, which no guide gives.

    -- as it is
    Text { text = "Make a change to the system, and this message is quite long ..." }   -- cut at one line
    -- as it should be
    Text { text = "...", wrap = true }   -- or: the guide says how a text takes several lines, and how many characters a line holds

## 173. A field of a new question does not get the focus when the question's content is the one on screen
Kind: awkward · Weight: medium · Ticket: #380 · Issue: none

`kachel doc guide surfaces` says `autofocus = true` gives the focus to a field "that appears new in the shown tree". When the
first question is refused with Tab and Enter, the dialog's content stays the same tree (its field is the same node), so the
second question's field is not new: the focus stays on the refuse button, and typing fails with E0025. The dialog keys its
content by the question's id, so that every question is a new tree.

    -- as it is
    a field in the same place keeps its node: autofocus does not apply to the next question
    -- as it should be
    the guide says that a field whose `if` or `for` item is replaced is new, and how to make a new question new (a `key`)

## 174. The step of polkit is a wait with no text while the helper checks an answer, and the guide does not say so
Kind: docs · Weight: low · Ticket: #380 · Issue: none

`kachel doc kachel/polkit` says `step` is "what the helper asks for now", and gives `Secret`, `Shown` and `Wait`. While the
helper checks a typed password, the step is `Wait("")` (the text is empty, and no prompt is open); the guide does not say
that the step changes while a check runs. The dialog reads `busy` for it.

    -- as it is
    step = Wait("")   -- while the helper checks the password, no prompt is open
    -- as it should be
    the guide says that the step is a wait while an answer is checked, and `busy` is the way to know it

## 175. A question that names no account has an empty `user`, and the helper is started with an empty argument
Kind: docs · Weight: low · Ticket: #380 · Issue: none

`kachel doc kachel/polkit` says `user` is "the account the helper is started for", and `users` gives each account with its
`label` ("uid N" for an account without a name). For an account without a name, `user` is "" and the helper's argument is
"" too (the helper's log has an empty line). The guide says the label is shown, but does not say that `user` is then empty.

    -- as it is
    Question.user = ""   -- for the account uid 4242, which has no name
    -- as it should be
    the guide says that `user` is "" for an account without a name, and that the helper then gets "" (use the label)

## 176. The button of a row is written twice: `parts.Dialog` keeps its own copy of the look of a button
Kind: awkward · Weight: low · Ticket: #380 · Issue: none

`parts/dialog.kl` draws its buttons inline, and the administrator dialog needs a row of buttons with a field above it, which
`parts.Dialog` cannot take. A `parts.Button` is added at the end of `parts/dialog.kl`, with the same look; `Dialog` keeps its
inline copy, since its own code is not to be renamed or reformatted. Two copies of one look should become one component.

    -- as it is
    Dialog { for i in ... Box { ...the button look... } }   -- and parts.Button, the same look again
    -- as it should be
    Dialog uses parts.Button for each of its buttons

## 180. A text in a column of a `Scroll` has no box, so it is never cut and it widens the page
Kind: awkward · Weight: medium · Ticket: #363 · Issue: none

`kachel doc guide styles` says a line is cut to its box, and that the box is the width a `Row` gives a text with `min_width = 0px`
and `shrink = 1`. A text in a `Column` inside a `Scroll` gets no width at all, so a long line is as wide as its text: the column
takes the width of the longest line, and the page is pushed out of the window. The settings pane is 502 px at the default
density (720 px window, 14 px frame, 170 px pages, 20 px gap), and the window's own problem text is capped at `settings_text`
(520 px), which is wider than the pane. The themes page cuts its long texts with `max_width` (480 px, `theme.sizes.settings_pane`)
and shortens a long path in its row by hand.

    -- as it is
    Scroll { Column { Text { text = long_reason, min_width = 0px, shrink = 1 } } }   -- no ellipsis; the window is pushed out
    -- as it should be
    the guide says how a text in a Scroll gets its box (a width of the column, or max_width), or Scroll gives its column the width it has

## 182. No program can put a text on the clipboard, so a line that the user should paste cannot be copied by a click
Kind: missing · Weight: medium · Ticket: #363 · Issue: none

`kachel doc guide clipboard` says `put(id)` puts an entry of the history on the clipboard, and the history holds only what was
copied. A program that has a text of its own (the include line of the color file for niri on the themes page) has no way to put
it on the clipboard, so the page shows the line and cannot copy it. The rule of the order was "a click copies it if the clipboard
guide has a way, else a finding".

    -- as it is
    clipboard.put(id)          -- only for an entry that is in the history
    -- as it should be
    clipboard.copy(text, callback)   -- an action that puts a text on the clipboard, with Ok or Err as a handler

Again: `launcher/launcher.kl` (#367), the emoji and the calculator result are copied by a started `wl-copy` (`proc.spawn`), because
the clipboard guide has no text copy. A failure shows in the launcher as "could not copy".

## 183. A fake file cannot change while the run goes on, so a test of a followed change needs the real file system
Kind: missing · Weight: medium · Ticket: #363 · Issue: none

`kachel doc guide services` says `--fake fs=DIR` gives the files of a directory, that writes stay in memory, and that `DIR` is not
changed. A palette file that the shell follows (`fs.watch`) can therefore only be changed by the program itself in a headless run.
The test of the palette file uses the real file system in a folder of the test, with `XDG_STATE_HOME` set to a folder of the test
and no `--fake fs`; the shell then follows the file that the test writes.

    -- as it is
    --fake fs=DIR      -- a change of DIR while the run goes on is not seen, and DIR is not changed
    -- as it should be
    a fake that answers a change of a file at a time of the fake clock, such as `events` in the fake niri file

## 184. A program in a folder of its own reaches the shared packages only through links, and no guide says so
Kind: docs · Weight: medium · Ticket: #363 · Issue: none

`lock/` and `gallery/` hold symbolic links to `theme`, `look`, `parts`, `settings` and `fonts`, and a link is needed for every
package that a linked package imports. The lock imports `settings`, which now imports `themes`; the error is "unknown package
`themes`, looked for the package in `lock/themes`", and the test of the lock failed until `lock/themes` was linked. The guide for
widgets says to copy a package into the project, but nothing says that a program's own folder needs a link for each shared package
and each package below it.

    -- as it is
    error[E0207]: unknown package `themes` (looked for the package in `lock/themes`)
    -- as it should be
    the guide says which packages a program's folder needs (the links of the imports, transitively)

## 185. The language guide has no chain of `else if`, so a third branch needs a nested `if` with an `end` of its own
Kind: docs · Weight: low · Ticket: #363 · Issue: none

`kachel doc guide language` shows `if ... then ... else ... end` only. A chain of three branches is written as a nested `if` in
the `else` arm, with one `end` for each `if` (`if a then x else if b then y else z end end`). Without the second `end` the
compiler says `expected ...` at a place that is not the cause. The form was found by trial.

    -- as it is
    if a then x else if b then y else z end end
    -- as it should be
    the guide shows the chain (an `else if` form, or `elif`), with the `end` count

## 186. A new field of a record type is named in every literal of the type, and the literals of the settings pages each changed
Kind: awkward · Weight: low · Ticket: #363 · Issue: none

`kachel doc guide language` has records without optional fields (see 100). `Setting` gained `dots: [Color]`, so each of its nine
literals in `settings/look.kl` and `settings/about.kl` names `dots = []` as well. A default for a field of a record type would let
a page add a field without changing the pages that do not use it.

    -- as it is
    {id = "look.floating", ..., changed = ..., dots = []}   -- every literal names the new field
    -- as it should be
    a record field may have a default value, or a record may be extended with `with` at the type

## 187. The tints of the soft look are not steps from its ground towards its text, so the one colour function cannot give them exactly
Kind: awkward · Weight: medium · Ticket: #363 · Issue: none

The order says the shell computes its raised surface, line, dim text and idle mark from the ground and the text, and that
the soft look has exactly today's colours. Today's tints are not steps of the soft ground (#221f26) towards its text (#ece3dc) in
OKLab or in sRGB: the closest steps differ by up to 6 of 255 in a channel (the line is #7a7476 as a step, #7d6f7c as today).
So the soft record carries its four tints as given values (`Tints` in `theme/palettes.kl`), and the other themes derive theirs as
steps (`derive_tints` in `theme/colors.kl`). The test "the soft look of the table is the look the shell had" compares every
colour.

    -- as it is
    line = toward(mix(ground, text, 0.472), pole, ...)   -- #7a7476 for soft, today #7d6f7c
    -- as it should be
    the user decides: the given tints for soft, as built, or an accepted change of soft to its steps

## 188. `len` of a text is `str.len`, and the error for the global `len` of a text says only that an array is expected
Kind: docs · Weight: low · Ticket: #363 · Issue: none

`kachel doc std/str` lists `len: fn(string) -> int`. The global `len` takes an array, and `len(text)` gives `error[E0301]: expected
[a], found string`, which does not name `str.len`. The guide of the arrays does not say that a text has its own `len`.

    -- as it is
    len(id)             -- error[E0301]: expected [a], found string
    -- as it should be
    the error names str.len for a text (the fix line, as E0201 has it)

## 189. `kachel check` of a folder that is not the project root reports every import of a package as unknown
Kind: awkward · Weight: low · Ticket: #363 · Issue: none

`kachel check themes` (the folder of a package) reports `unknown package theme`, with `looked for the package in themes/theme`,
because imports are resolved from the folder that is given. The check of the project root (`kachel check .`) is clean. The
message does not say that the check must start at the project root.

    -- as it is
    kachel check themes   -- error[E0207]: unknown package `theme` (looked for the package in `themes/theme`)
    -- as it should be
    the message says the check must start at the project root, or the folder of a package is resolved as its own root

## 190. A text in a column is not cut with an ellipsis, and the guide does not say what gives it its width
Kind: docs · Weight: low · Ticket: none · Issue: none

The styles guide says a line is cut when its box is narrower, and that the box is the width the element gets from its `width`,
its `max_width` or a `Row`. A `Text` in a `Column` that sits in a `Row` of the face of a panel got no width from the `Column`:
the text ran on at its full width (991 px in a 308 px card), although it had `shrink = 1` and `min_width = 0px`. It worked
once the `Column` had `grow = 1`, `shrink = 1`, `min_width = 0px`, and the line had a `Row` of its own around it.
The clipboard had the same: a line of 10 000 characters measured 7 617 px in `clipboard/rows.kl` and ran under the buttons.

    -- as it is
    Column { Text { text = long, min_width = 0px, shrink = 1 } }   -- 991 px in a 308 px card, no ellipsis
    -- as it should be
    the guide says that a Column gives its texts its width, or that a Text in a Column needs a Row, as in the Row case

## 191. The tree gives the box of a node that a scroll moved only in the JSON, and its id is in two places
Kind: tooling · Weight: medium · Ticket: none · Issue: none

`kachel inspect tree` gives the layout box of each node, and a child of a `Scroll` that has moved is at its layout place in
that text; the box where it is painted is in the JSON as `painted`, and only for the nodes that differ from the layout. The
`Scroll` itself has its id at the node, while the other nodes have it in `props`. A test that reads the text tree for a row of a
scrolled list takes the wrong place, and it passed or failed by chance. The helper `node_box` of `tests/lib.sh` reads the JSON.

    -- as it is
    kachel inspect tree surface=panel-1        -- row 13 at y 430, the Scroll at y 14 with offset 188: painted at 242
    -- as it should be
    the text tree gives the painted box of a node when it is not its layout box, as the JSON does

## 192. A line of keys wider than its panel is cut with no ellipsis, and a panel's width is fixed
Kind: bug · Weight: high · Ticket: none · Issue: none · Status: gone with #382 (the line of keys was taken away, `?` lists the keys)

The line of keys of the tray list has five keys, 382 px wide at the normal size. The list was 280 px wide (252 px of inner
width), so "Esc close" ran past the frame and was not drawn: the status row does not shrink and has no ellipsis, and a panel
has one fixed width for all its content, so no list of keys can be made to fit. The fix was a wider panel (420 px, see
`theme`) and a scroll for the rows; nothing in Kachel says how wide a line of keys is before it is laid out.

    -- as it is
    status of 5 keys: Row 382 px in a Column of 252 px; "Esc close" at x 277, cut by the frame
    -- as it should be
    a line of keys that does not fit wraps or is cut with an ellipsis, and a panel can size to its content (or a status
    line can say its width to the entry)

## 193. A text is one line and is never broken at its words, so a long line is cut, and a row of words is the only way to wrap it
Kind: missing · Weight: medium · Ticket: none · Issue: none

A `Text` is one line (styles guide, "Text values"): a text wider than its box is cut with an ellipsis. The key descriptions of
`?` and the niri line of the themes page are longer than their columns. `Text` has no `wrap`, and `Row { wrap = true }` wraps
its children only, so each word (or path piece) is a `Text` in a wrapping `Row`. The styles guide does not say this. A single
word wider than its row is still cut.

    -- as it is
    Text { text = "the first and the last day of the month" }   -- one line, cut at its box
    -- as it should be
    one sentence in the text section: "A text is one line; to break it, make a `Row { wrap = true }` of its words"

## 194. An element id must be unique on its surface, and an optional id is a duplicate when it is empty
Kind: docs · Weight: low · Ticket: none · Issue: none

A component that names a `Text` with a parameter `id` is given a default, but a default of `""` makes every such text one
duplicate id (W0015 on the surface), as does any fixed default. The title of a frame is therefore `frame-title-{title}`, which
is unique only while one surface does not show two frames with the same title. The guides say that an id is for `find`, not
that it must be unique per surface across the components that take one.

    -- as it is
    a parameter `id = ""` on a component: W0015 "duplicate element id ``" when two instances share a surface
    -- as it should be
    one sentence in the ids section: "Two elements with one id on a surface are a fault (W0015); a component that sets an id must derive it from its own data"

## 195. `array` has no length function, and the error for the missing name says only that it is not in the package
Kind: docs · Weight: low · Ticket: none · Issue: none

`std/array` has no `len`, and `array.length` is not there either: `kachel check` says "package `array` has no item `len`". The
count of a list is `array.fold(xs, 0, fn(n, x) n + 1 end)`. The function list in `kachel doc std/array` does not name one.

    -- as it is
    array.len(parts)   -- error[E0210]: package `array` has no item `len`
    -- as it should be
    `std/array` has a `length` function, or the guide names the fold that counts a list

## 245. A picture can only fill or fit its box: there is no tile, and no way to ask a picture's own size
Kind: missing · Weight: medium · Ticket: #377 · Issue: none

`kachel doc guide styles` gives `fit` as `Stretch`, `Contain` and `Cover`. The wallpaper of the user can be "tile" (the picture
at its own size, repeated to fill the monitor), and it cannot be drawn: no fit repeats a picture, and a program cannot read the
size of a picture before it is shown (the `size` is in the scene only). The package has `fill` and `fit`, and no `tile`.

    -- as it is
    Box { paint = [Image(path, {fit = Cover})] }   -- the fits are Stretch, Contain and Cover; no tile, no natural size in a program
    -- as it should be
    a fit that repeats the picture at its own size, or the natural size of a picture as a source (read when it is ready)

## 246. A Scroll does not say where it is, so a window of previews cannot follow the wheel
Kind: missing · Weight: medium · Ticket: #377 · Issue: none

`kachel doc guide styles` says a computed picture is "read the first time the picture is drawn", and a child cut off by a
`Scroll` is still drawn: a grid with one `Image` per file read all 300 pictures of the folder. The grid now reads only the
rows near its cursor (`near_rows` in `wallpaper/picker.kl`: the cursor's row and two above and below, 15 pictures at most), and
the other places stay empty, so the page keeps its height. What is left: the program cannot read the offset or the visible part
of a `Scroll`, so the window follows the cursor only. The wheel moves the page (the innermost `Scroll` takes it, and the grid
never sees it), and the previews it brings into view stay empty until the cursor moves.

    -- as it is
    wheel over the grid: the page moves, and the previews it shows are empty until the cursor moves
    -- as it should be
    a way to read the offset or the visible part of a Scroll, or a picture that is read when its box is in the view of its Scroll

## 247. A page of a settings window cannot take the keys of a grid, because the window takes Tab
Kind: awkward · Weight: medium · Ticket: #377 · Issue: none

`kachel doc guide surfaces` says a key goes to the `on_key` handlers first and Tab moves the focus when none takes it. The
settings window's `on_key` takes Tab (it moves between the pages and the settings), so a keyboard user cannot reach a focusable
grid below the rows of a page by Tab: the focus never moves there. The wallpaper page adds a pane of its own to the window
(`Grid` in `settings/settings.kl`): Enter on the row of the picture hands the keys to the grid, Escape gives them back.

    -- as it is
    window on_key = Tab consumed; focusable grid below the rows is unreachable from the keyboard
    -- as it should be
    a window whose page has its own keys passes them on first, or Tab moves the focus when the page does not want it

## 249. A picture that is already read shows without its fade, and the guide does not say so
Kind: docs · Weight: low · Ticket: #377 · Issue: none

`kachel doc guide motion` says "the first value never animates". A computed picture that another element has read before (a
preview of the page) is ready at the first frame, so `opacity = if ready then 1.0 else 0.0 end ~ Ease(400ms)` shows the picture
at once. It fades only when it is given a `starting` block with `opacity = 0.0 ~ ...` (the fade then runs from its start). The
guide of `on_load` says it is called "in the same frame as the picture", which does not say that the first frame can already
hold it.

    -- as it is
    Box { opacity = if ready then 1.0 else 0.0 end ~ Ease(400ms), on_load = ... }   -- no fade for a picture read before
    -- as it should be
    the guide says what the first frame holds for a picture that is read already, and that `starting` gives the fade

## 251. The fake of niri's plugs and unplugs follows the clock of the inspector, and the guide does not say it
Kind: docs · Weight: low · Ticket: #377 · Issue: none

`kachel doc guide services` says the fake's `events` are `after_ms` "on the loop's clock". A run that only waits or sleeps does
not reach the event: a monitor that the fake plugs after 1000 ms is still missing after three seconds of `sleep`. Only
`insp clock.advance by=1500` moves the clock far enough (as `tests/bar-monitor-follows.sh` does). The guide names neither.

    -- as it is
    events: [{after_ms: 1000, plug: ...}]   -- the plug never comes while the run only sleeps
    -- as it should be
    the guide says the loop's clock moves by `clock.advance` of the inspector, and that a sleep does not move it

## 252. A `Text` in a column that is narrower than the text is not cut at the column, it runs over the next column
Kind: bug · Weight: medium · Ticket: #377 · Issue: none

`kachel doc guide styles` says a line wider than its box is cut and ends in "…". A `Text` in a `Column` of `width = 160px`,
which sits in a `Row { wrap = true }`, runs over the next column: the names of the previews overlapped each other until the
`Text` got `max_width` as well. The guide does not say that the column's width is not the limit of the text.

    -- as it is
    Column { width = 160px, Text { text = "long-picture-name-01-of-twelve.png" } }   -- the text runs past 160px
    -- as it should be
    the text is cut at the width of its column (as the guide says), or the guide says that `max_width` is the limit

## 266. `kachel inspect` panics when an early-closing stdout consumer stops it from writing the whole tree
Kind: bug · Weight: medium · Ticket: #377 · Issue: #411

A normal `head`, `grep`, or `awk` consumer may close stdout after it has the line or value it wants. The inspector CLI should end
cleanly in that case. Instead, `kachel inspect ... tree` can panic in Rust stdout I/O: `failed printing to stdout: Broken pipe (os
error 32)`. In `prompt/tests/wallpaper-grid.sh`, `bounds_of` asks for the text tree and pipes it to `awk`, whose `exit` stops reading
after it finds the requested node path. The exact same run passes all 18 checks and gives correct bounds, but repeats the panic 15
times in three runs. It is also test reliability: test helpers pipe large trees into short-lived tools, and the panic is noisy even
when the assertion passes.

    -- as it is
    kachel inspect --socket S tree surface=window-1 | awk -v want=P '{ if (p == want) { print s; exit } }'
    thread 'main' (...) panicked at .../stdio.rs:1209:9: failed printing to stdout: Broken pipe (os error 32)
    -- as it should be
    kachel inspect ... ends with success or the CLI's normal pipe-status behavior, and no panic or panic text,
    because the downstream `awk` process closed its read end after finding the wanted line

## 230. Floating surfaces cannot stack: one `Floating` is one surface at one spot, so a stack of toasts is one panel
Kind: missing · Weight: medium · Ticket: #372 · Issue: none

`parts/floating.kl` puts one frame at `Under`, `Centre` or `Corner`, and a surface has one place. The toasts must stack at the
top right, each a frame with its own title, and the next one below the last. The stack is one `Panel` with a `Column` of frames
in `notifications/toasts.kl`, not a `Floating` per toast, and it gets no `TopRight` spot in `Floating`.

    -- as it is
    a Floating is at one spot; a second one at the same spot overlaps the first
    -- as it should be
    a spot for the top right below a bar, and a way to stack several floating surfaces in it (or one surface with frames)

## 231. A panel's `margin` is one value for all its edges, so a top-right panel below a bar has the same gap on the right
Kind: missing · Weight: medium · Ticket: #372 · Issue: none

`kachel doc guide surfaces` says `margin` is "the gap to the edges the panel sits on". The toasts sit under a bar of 36 px with a
gap of 8 px from the top, and 8 px from the right edge. One margin gives 44 px on both; the toast panel uses `padding` of the shadow
for the clear area too, and the surface's box is its content. The right gap is therefore 44 px instead of 8 px.

    -- as it is
    Panel { position = TopRight, margin = 44px }   -- 44 px from the top and from the right
    -- as it should be
    a margin per edge, as `padding` has it (`margin_top`, `margin_right`), or a margin that a top-right panel takes from its top only

## 232. Closing a toast takes the notification out of the history too, and the history is not kept "on" as the spec wants
Kind: missing · Weight: medium · Ticket: #372 · Issue: none

`kachel doc guide notifications` says `dismiss(id)` "leaves the screen and the history", and `dismiss_all()` the same for
everything. The toast of a click, the middle click and the right click therefore remove the notification from the panel's list as
well. The spec wants the history to go on. There is no action that takes a notification off the screen and keeps it in the
history. Also the service's history limit counts shown notifications, so a toast that is shown is never dropped from the history.

    -- as it is
    dismiss(id): off the screen and out of the history; the sender is told
    -- as it should be
    hide(id): off the screen, kept in the history, the sender is not told (or a reason for it)

## 233. A held notification cannot get a minimum time after the pointer leaves, and its remaining time cannot be read
Kind: missing · Weight: medium · Ticket: #372 · Issue: none

The spec says the time of a toast stands while the pointer is on it and "goes on with at least 2 s after it". `hold` and `release`
give back "the time that was left", which can be 0.1 s. There is no way to ask for a minimum after `release`, and no source that
gives the time left, so the thin line at the lower edge (the rest of the time, shown under the pointer only) cannot be drawn. The
line is left out.

    -- as it is
    release(id): the time that was left, whatever it is
    -- as it should be
    release(id, at_least): the time goes on with at least `at_least`; and a source `remaining(id)` for the line of the rest

## 234. The mode "no history" cannot be said: a shown notification is always in the history
Kind: missing · Weight: low · Ticket: #372 · Issue: none

The spec has four rules per program: normal, no toast, silent and no history. `kachel doc guide notifications` says a shown
notification "is always in" the history. A toast without a history entry cannot be made, so "no history" is a `Drop`: no toast and
no entry, and the sender is told that it closed. The difference between "no toast, no history" and "toast, no history" is lost.

    -- as it is
    Show(t) keeps the notification in the history; Keep keeps it there without a toast; Drop removes it
    -- as it should be
    a verdict that shows a toast and keeps nothing in the history (if the spec wants it)

## 235. An attached panel's keys are commands only: a letter such as `d` or `n` cannot reach the panel's entry
Kind: awkward · Weight: medium · Ticket: #372 · Issue: none

`panels/panels.kl` gives each entry `command: fn(parts.Cmd) -> bool`, and `parts.cmd_of` maps the keys to `Cmd` values. A letter that
is no `Cmd` is `Nothing`, which the entry receives as `Nothing` with no letter, so no panel can use `d` for delete or `n` for a
switch. The clipboard is a `Floating` and has its own key handler, so it does not meet this. The notifications take delete and
the switch from a menu (`m`, then buttons), and Delete (the key) is no `Cmd` either.

    -- as it is
    command(c: parts.Cmd): bool   -- `d` arrives as Nothing
    -- as it should be
    the entry gets the key's name and text as well, or the Cmd enum has Delete and a letter command the guide lists

## 236. A text field needs an `on_submit` though a search needs none, and with one Return does not reach the panel
Kind: awkward · Weight: low · Ticket: #372 · Issue: none

`parts.Field` has `on_submit` as required (E0305), and `surfaces` says Return goes to `on_submit` "when there is one", so Return
never bubbles up to the panel's keys. The search passes `on_submit = fn(t) submit() end`, which runs the panel's choice itself.

    -- as it is
    Field { ..., on_change = ... }   -- E0305: missing on_submit
    -- as it should be
    on_submit optional in the field, or a name for "let Return bubble"

## 237. The title of a frame is cut at its top: its text is taller than the 1 px line that holds it
Kind: bug · Weight: medium · Ticket: #372 · Issue: none · Status: fixed in #382 (the title stands whole in the line, in the prompt itself)

`parts/frame.kl` `Title` is a `Row` one frame line (1 px) high with the text in it. In a headless picture the upper part of the
title text is cut, at the clipboard panel as well as at the notifications panel and at the toasts: "clipboard", "notifications",
"mail". The text's box is 17 px high at y = 12 in the tree, and the panel starts at y = 0, so the cut is not the panel's edge. The cause
is not in the guides: the text is 17 px high inside a row that is 1 px high, and the cut is where the row ends.

    -- as it is
    the title's upper half is cut in the picture (the clipboard panel, the toast, the history)
    -- as it should be
    the title whole, centred on its line, as `Title` says it is

## 238. A text in a column takes no width from the column: a long line is not cut unless the text has its own width
Kind: awkward · Weight: medium · Ticket: #372 · Issue: none

The styles guide says a line is cut when its box is "the width a `Row` gives it when the text sets `min_width = 0px` and `shrink
= 1`". In a `Column` with `align = Stretch` the text keeps its full width: a title of 98 characters was 849 px wide inside a toast
of 360 px and was not cut. Only `width = ...` on the text (or a `max_width`) cut it with an ellipsis.

    -- as it is
    Column { align = Stretch, Text { text = long } }   -- 849 px, not cut
    -- as it should be
    the guide says that the cross axis of a column does not give a width, and that `width`/`max_width` on the text is the way

## 239. A component's root cannot be stretched to the width of its parent, so a frame inside a toast is as wide as its content
Kind: awkward · Weight: low · Ticket: #372 · Issue: none

A `parts.Frame` is a `Box` of its content's width, and a component takes no `align_self`. The toast's frame was 190 px wide for a
short title and 297 px for a longer one inside a toast that is 360 px. The fix is a `Column` with `align = Stretch` around it, and
a `width` on the row of the body. A component's props cannot say "fill the parent".

    -- as it is
    parts.Frame { title = ..., body = ... }   -- as wide as the body
    -- as it should be
    Frame takes the width of its parent, or a `width` prop

## 240. The guide of `kachel/notifications` sends a reader to `examples/bar`, which a program cannot see
Kind: docs · Weight: low · Ticket: #372 · Issue: none

`kachel doc guide notifications` says the sample bar shows its toasts in `examples/bar/toasts.kl` (#269), and that the history of
the sample bar is `examples/bar/history.kl`. A program that only has the binary has no such file, so the guide names two
references that it cannot open. The toasts' layout has to be found by trying.

    -- as it is
    "The sample bar shows its toasts ... examples/bar/toasts.kl (#269)"
    -- as it should be
    the layout of a toast in the guide itself, or a reference that the binary has (`kachel doc`)

## 241. The other toasts do not glide up when one leaves: a layout change is instant
Kind: missing · Weight: low · Ticket: #372 · Issue: none

The spec says the others glide up when a toast leaves. A `Column` places its children again at once, and a binding cannot give a
child a position that glides from the old place to the new one (a `translate_y` from the old height is unknown to the program).
The toasts leave to the right, as specified, and the others jump up.

    -- as it is
    the others jump up when one leaves the column
    -- as it should be
    a motion on the place of a child in a column, or the height of the leaving child as a value that the others glide from

## 242. The list helpers of the clipboard belong in `parts/`: the notifications copy them, since importing the clipboard cycles
Kind: missing · Weight: medium · Ticket: #372 · Issue: none

`clipboard/rules.kl` has `matches`, `age_text` and `window_start`, which the notifications need as well. Importing `clipboard` from
the notifications makes a cycle: `clipboard` imports `bar`, and the bar imports the notifications for its pill (E0205). The helpers
are copied into `parts/lists.kl` with tests; the clipboard keeps its own copies. One of the two copies should go, and `parts/`
should have the helpers.

    -- as it is
    clipboard/rules.kl: matches, age_text, window_start; parts/lists.kl: the same three
    -- as it should be
    one copy in parts/, used by the clipboard and the notifications

## 243. Another notification daemon that runs already is not told to let go: the shell only waits in the bus queue
Kind: missing · Weight: medium · Ticket: #372 · Issue: none

The spec says another notification service that runs already is told. `kachel/notifications` `start` owns the name and, when another
program owns it, waits in the queue of the bus (the dbus guide: W0022, the name is taken over when the other lets go). Nothing in the
guide asks a running daemon to let go, and the shell has no call for it. Not done: the shell waits and takes the name over when the
other daemon stops; it does not tell the other daemon.

    -- as it is
    own(name): waits in the queue (W0022); no message to the owner
    -- as it should be
    a way to ask the current owner to release the name (the spec's "told"), or a documented rule that the user stops the other daemon

## 244. A package that the settings import drags into every program that has the settings: the lock needed a link to `notifications`
Kind: awkward · Weight: medium · Ticket: #372 · Issue: none

`lock/` shares its packages by symlinks: `lock/settings -> ../settings`, `lock/theme`, `lock/parts`, `lock/look`. The settings window
has a page of the notifications' rules, so `settings` imports `notifications`, and the lock failed with E0207 (unknown package
`notifications`). The fix is a symlink `lock/notifications -> ../notifications`. The lock does not start the service; the package is
only there to be compiled. A package imported by a shared package must be shared too, and nothing says so. Also a page's `below`
text that is wider than the window pushes the notes of the rows out of the window (no ellipsis at its edge), which the rules page met
with a hint of one long line; it now has four short lines.

    -- as it is
    lock/settings/settings.kl:15:8: error[E0207]: unknown package `notifications`
    -- as it should be
    the lock's package list says which packages it shares, and the page's `below` gets a width of its own

## 200. A module after a text cannot be placed, since the program measures no text, so the title takes the room that is left
Kind: awkward · Weight: medium · Ticket: #365 · Issue: none

The bar lays its modules out from their widths, and `place` in `bar/modules.kl` gives the title the room that the others leave
(at most its 420 px). The title's text may be shorter, so a short title leaves a gap of the title's full room before the next
module. The program has no way to read the width of a text, so it cannot pack the modules after a title tightly. The same
holds for any module after a text of unknown width.

    -- as it is
    a `Text` has no width the program can read; the title's slot is the room that is left, so "browser" leaves 420 px
    -- as it should be
    a `Text` gives its measured width to the program (a derived value), so the slot is the text's width, capped at its maximum

## 201. A package that the settings reach must be linked into the lock program by hand, and the lock's links are not checked
Kind: awkward · Weight: low · Ticket: #365 · Issue: none

`lock/` links the packages it uses (`fonts`, `look`, `parts`, `settings`, `theme`) by symlinks. The lock imports `settings`, and the
settings now import `arrange` (the module table and the arrangement), so `lock/arrange` has to be linked too. Without it the lock
fails with E0207 only when it runs, which a check of the shell does not show. `kachel check` of `lock/` would show it, but nothing
runs it against the shell's own packages.

    -- as it is
    lock/arrange -> ../arrange   (added by hand; otherwise E0207 "unknown package" at start of the lock)
    -- as it should be
    a program's package list follows its imports, or `kachel check` of each program is part of the tests

## 202. A press by coordinates on a row cut off by a `Scroll` is not delivered, while a click by node reaches the same row
Kind: misleading · Weight: medium · Ticket: #365 · Issue: none

On the settings page the rows of the bar page run past the visible part of the page's `Scroll` (the window is 480 px tall). A
`pointer ... action=down` at the centre of the row at the bottom gives `"pressed": null`, so no drag starts. A `click node=` on the
same row reports the row as clicked, and the row at the top, which is visible, takes the press. The guide says a click needs its
release inside the visible part of every `Scroll` above it, but it does not say that a `pointer` press is refused there while
`click` is not.

    -- as it is
    pointer down at the row cut off by the Scroll: pressed null; click node=#row: clicked
    -- as it should be
    the guide says that a press and a click both need the visible part, or that `click` is refused too

## 203. The sweep of a panel initially followed the fixed panel table, not the arrangement
Kind: awkward · Weight: low · Ticket: #365 · Issue: none

`panels.open_on` originally decided the sweep direction from the fixed order of `panels.entries`. A user who moved the clock to
the left of the control pill still got a sweep based on the table. Built in #365: `panels` reads the shared `arrange` package and
uses each panel's module place; it does not import `bar`, so the dependency stays acyclic. The package test uses a reversed layout
and confirms the sweep order follows it.

    -- as it was
    index_of("calendar") > index_of("control") always, so the sweep goes right from control to calendar
    -- as it is now
    index_in(arrange.layout, "calendar") > index_in(arrange.layout, "control")

## 204. The ticket says "right: ... load (off by default)", which can mean a module in the right group that is not shown, or one that is not used
Kind: docs · Weight: low · Ticket: #365 · Issue: none

A group list and an on/off state are two things; the order lists the load between the tray and the battery "(off by default)".
The build makes the load a module of the group `off` by default, placed after the used modules, and it joins a group when the
user takes it in. The order file of the ticket should say which of the two it means.

    -- as it is
    right: media, tray, load (off by default), battery, control, clock
    -- as it should be
    either load in the right group and hidden, which needs a third state, or load in "not used" (built this way)

## 205. A settings page is a list of settings, so a page with its own layout needs a test in the shared window
Kind: awkward · Weight: low · Ticket: #365 · Issue: none

`settings/settings.kl` draws every page as the same list of rows (`Rows`), with the focus and the keys of the rows. The bar page
draws its rows itself (`Arrange`, with its groups and its drag), so the shared `Rows` has to check the page's name (`if page ==
"bar"`) to draw nothing. A page that draws itself needs a way to say so, and the page list should not know the bar.

    -- as it is
    component Rows()
      if page == "bar" then Column {} else parts.List { ... } end
    -- as it should be
    a page says whether it draws its own rows (a field of `Page`), and `Rows` takes only the pages that do not

## 206. A stage attached to a bottom bar needs its own mirrored geometry
Kind: missing · Weight: medium · Ticket: #365 · Issue: none

The existing stage (`panels/stage.kl`) was anchored at the top, with its frame growing down. For a bottom bar the stage must be
anchored at the bottom, its frame must grow up, and its seam shader must be mirrored. The surface guide did not describe this
composition. Built in #365: the stage and frame follow the chosen edge, the seam mirrors, and the panel-title edge changes too;
`tests/bar-bottom.sh` and `tests/bar-panels-two.sh` exercise the attached panel on the bottom edge.

    -- as it was
    Panel { position = TopLeft, ... } with a frame that begins above the stage
    -- as it is now
    Panel { position = if bottom then BottomLeft else TopLeft end, ... } with mirrored stage geometry

## 207. A bar cannot stop reserving its height, so "hide itself" cannot give the space back while it is on
Kind: missing · Weight: high · Ticket: #365 · Issue: none

The bar is a `shell.bar` surface, 36 px tall, and the docs of `kachel/shell` say it is a bar with its height, without an option
to reserve no space (only `background` says "reserves no space"). The hiding slides the ground out of the surface (`bar/bar.kl`,
`hidden_offset`, with a 2 px strip left) and the surface keeps its 36 px band, so the windows still keep that band while the bar
hides. Built: the slide, the strip, the return by edge, by an open panel and by `kachel call bar toggle` (`tests/bar-hide.sh`).
Not built: the space. A fix would make the bar a `Panel` with a changing `exclusive_zone` (a Panel's exclusive zone is changed in
place, as the inspector's Panel props show), which means `main.kl` opens the bars as panels instead of `shell.bar`. Not done in #365.

    -- as it is
    shell.bar({output, anchor, height}, root) keeps 36 px of the output while hidden
    -- as it should be
    a bar whose exclusive zone is 0 while it hides (a Panel with exclusive_zone changed), or a shell.bar option for it

## 208. A floating surface's exact gap from the bar is hard to check headlessly
Kind: missing · Weight: low · Ticket: #365 · Issue: none

The floating session menu is expected to keep the look's 8 px gap from a bottom bar. The inspector reports the panel's tree and
margin, but not its output-relative origin, so `tests/bar-bottom.sh` confirms that the menu opens and that the OSD clears the bar,
not the exact floating gap. An earlier suspicion that `painted_of` read a child instead of `bar-ground` was wrong: the new
`bar-hide` assertion confirms the ground's own painted width is the full 1920 px surface.

    -- as it is
    the surface tree has no output-relative origin to compare with the bar
    -- as it should be
    an inspector answer gives the surface's output-relative bounds, or the guide shows a reliable way to derive them

## 209. The title of an attached panel is half cut where its frame meets the surface's edge, at a top bar and at a bottom bar
Kind: awkward · Weight: medium · Ticket: #365 · Issue: none · Status: fixed in #382 (the title stands whole in the line, in the prompt itself)

The title of a frame stands on its edge line, centred on it (`parts/frame.kl`, `Title`: a 1 px row with the text, text 17 px
tall). An attached panel's title is on the edge away from its bar: the bottom edge for a top bar, the top edge for a bottom
bar. There the text reaches 8 px past the frame, and the panel's surface ends at the frame, so that half is cut. Measured in
this run with `insp --json tree` on a top bar: the frame ends at y 262 and the title's Row is at y 261 (h 1), while its Text is
painted at y 253 to 270. A screenshot of the same panel shows "calendar" cut at its lower edge. On a bottom bar (`control`,
`calendar`) the top half is cut the same way (pictures `r365-top-calendar-check.png` and `r365-bottom-calendar.png` in the
notes' pictures folder). The tests check the frame's bounds
and not the painted title, which is why the suite passes.

    -- as it is
    the title's Text overhangs the frame by 8 px on the side away from the bar, and the panel's surface clips it
    -- as it should be
    the attached panel's surface takes the half of the title's height beyond the frame, or the title stands inside the frame's
    padding; and a test asserts that the title's painted bounds lie inside the stage

## 220. The rising line of a panel is in `panels`, so another package has to copy it
Kind: missing · Weight: low · Ticket: #368 · Issue: none

`panels/panels.kl` has `Line`, which makes a line of a panel rise after the lines above it. A package outside `panels` cannot
take it: `panels/control.kl` imports the package `control`, so the package cannot import `panels` back (E0205). The control
center's content therefore has its own `Rising`, with the same three lines of `theme.rise`. Media's panel has no such line and
rises its list with `wait` only.

    -- as it is
    panels.Line { n = 3, wait = wait, body = ... }      -- not usable from a package that the table imports
    control.Rising { n = 3, wait = wait, body = ... }   -- the copy in control/panel.kl
    -- as it should be
    parts.Line { n = 3, wait = wait, body = ... }       -- one component of parts/, which the panels and the packages take

## 221. A press on a slider does not give the focus of its panel to the slider
Kind: bug · Weight: medium · Ticket: #368 · Issue: none

`parts.Slider` in `managed` mode passes the keys to its caller, and it gives no press to the caller: a click on its track
sets the value only by a drag (`on_drag`), so the panel's focus stays on the item that had it before. Then Left and Right
act on that item, not on the slider that was clicked. The panel sets its focus in `on_change` (a drag), not in a click.

    -- as it is
    click on the track of the brightness slider; Right       -- Right changes the tile that had the focus
    -- as it should be
    a press on a managed slider gives the panel a callback (like `on_click` of a row), so the panel moves its focus there

Fixed in #368: `parts.Slider` calls `on_pick` on a press, and the control center sets its focus there. A separate `relative` mode
keeps the control-center drag relative to its starting value without changing the pointer-position behaviour of other sliders.

## 222. The order names `settings.open(page)`, and the settings have `open_page(name)`
Kind: docs · Weight: low · Ticket: #368 · Issue: none

The order of #368 says that "more…" opens the settings through `settings.open(page)`. The package of the window has
`pub fn open_page(name: string): Result[(), string]`, and `open` is a state (a bool of the window). The order's name is not in
the code; the panel calls `open_page`, and a page that does not exist opens the first page, as the order says.

    -- as it is
    settings.open(page)     -- in the order; no such function
    -- as it should be
    the order names the function that exists: settings.open_page(name)

## 223. The height of a line of text is not known before the layout, so a panel cannot compute its height exactly
Kind: missing · Weight: medium · Ticket: #368 · Issue: none

The height of the control center follows its content by a rule (`control/rules.kl`, `panel_height`). The line of keys of the
stage is not a fixed height: in one layout the line measured 17 px, in another 16 px, with the same keys. A `Text` is 16 or 17 px
too, depending on the layout around it. The rule has to use a number, and the frame then ends one padding under the line of
keys only for the number that the layout gives. `tests/panels-fit.sh` checks that padding and catches a change.

    -- as it is
    a text's height is known only after the layout: 16 px here, 17 px there, for the same face and size
    -- as it should be
    a way to ask the height of a text at a size and a face (before the layout), or a line height in the look

## 224. The title of a bottom frame is cut by the surface of its stage
Kind: bug · Weight: medium · Ticket: #368 · Issue: none · Status: fixed in #382 (the title stands whole in the line, in the prompt itself)

The frame of a panel has its title at the bottom left, centred on the bottom line (`parts.Title` with `edge = Bottom`, from
`panels/stage.kl`). Its lower half lies below the bottom line, and the surface of the stage ends on that line, so the lower
part of the title is cut. The same happens in the draft of the calendar (`drafts/look/strips/soft/panel-cal.png`, the word
"calendar"), and in the control center. "Nothing is cut without an ellipsis" is broken here.

    -- as it is
    the title "control" is drawn on the bottom line; its lower half is outside the stage's surface and is not painted
    -- as it should be
    the stage's surface is taller by the half line of the title, or the title stands inside the frame, above the line

Again: `control/panel.kl` and the pictures of #368 (`rest.png`, `no-services.png`): the word "control" is cut at the bottom line.

## 225. `kachel check .` panicked once on a package with several errors, in the diagnostic renderer
Kind: bug · Weight: medium · Ticket: #368 · Issue: none

While the control center was half written, `kachel check .` panicked in `crates/kachel-diag/src/lib.rs:24:25` with
`end byte index 16445 is out of bounds for string of length 14568`. The shell had a parse error in one file (E0101), unknown
packages in another (E0207), and a type error (E0312) whose message printed a whole record of the theme, about 15 KB. A small
package with two files (a type error in one and an unknown field in the other) and a shell with the parse error and the type
error did not panic, so the trigger is not known. The checker gave no diagnostic for the run.

    -- as it is
    thread 'main' panicked at crates/kachel-diag/src/lib.rs:24:25: end byte index 16445 is out of bounds for string of length 14568
    -- as it should be
    every error is printed, and a long type in a message is cut rather than indexed past its end

## 226. The power guide does not say when a reading of the profile changes after `set_profile`
Kind: docs · Weight: low · Ticket: #368 · Issue: none

`kachel doc guide power` says `set_profile(name, callback)` sets a profile. It does not say whether `profile()` shows the new
profile at once, as the audio guide says of a set volume ("shown at once, and it stays shown until PipeWire reports it"), or
only when the service says so. In the fake, a `Set` call does not change the property (the dbus guide: "A call never changes a
property"), so `profile()` keeps the old value until a `set` event of the file. The control center shows what the service
reports, so it keeps the old profile until then; that is right, but the power guide should say it.

    -- as it is
    set_profile(name, cb)   -- no word on what profile() shows afterwards
    -- as it should be
    the guide says that profile() changes when the service reports it (PropertiesChanged), and that a fake needs a set event

## 227. A `let` of state or of a derived value in a component is read once, and the checker says nothing
Kind: missing · Weight: high · Ticket: #368 · Issue: none

This is finding 38 again, met in #368: a tile and a slider read their table in a `let` of the component, and the tile did not
change when the state did (a press changed the record and the tree kept "off"). The checker accepts it, the tree is right
on the first frame, and no message says that the value is not followed. The fix is a read in each prop, as 38 says. A
diagnostic for a `let` of state or of a `derived` value in a component body would catch it at once.

    -- as it is
    component TileView({i})
      let t = tiles[i]          -- read once: the tile keeps the first value
      parts.Tile { on = t.on, ... }
    -- as it should be
    parts.Tile { on = tiles[i].on, ... }      -- read in each prop, or a warning at the `let`

## 228. The night light has no source for a temperature that another program sets, so its tile cannot show that change
Kind: missing · Weight: medium · Ticket: #368 · Issue: none

`kachel doc guide nightlight` says `temperature()` is "the temperature that is wanted, or None while the night light is off", the
value of the last `set`. `problem()` says `Taken` when another program holds the colours of an output, but not what that program
set. So the tile of the night light cannot show a colour set by another program, and the fake (`--fake nightlight=FILE`) has events
only for `taken` and `outputs`, so the case cannot be tested either. Done-when of #368 asks that the night light shows the state
when another program changes it.

    -- as it is
    temperature(): Option[int]      -- only the value of our own last set
    events: {"after_ms": N, "taken": true}
    -- as it should be
    a source of the temperature that is on the colours (or the fake's event sets the temperature, and it is reported by temperature())

## 255. The idle and lock guides send the reader to `examples/bar` for the stages, the session and the sleep
Kind: docs · Weight: medium · Ticket: #379 · Issue: none

The idle guide says that the sample bar "has the whole of it" (its stages), and the lock guide names its session, sleep and lock
screen files. A reader who has only the binary cannot open them, and the guide does not carry the code it means. Tried: the
stages are written out in the guide only as a sketch of `niri.power_off_monitors()` and `lock.start`.

    -- as it is
    "The sample bar has the whole of it (`examples/bar/stages/stages.kl`)" and "(`examples/bar/sleep/sleep.kl`)"
    -- as it should be
    the guide carries a complete stage package, or the bar's package is a `kachel doc` example that the binary prints

## 256. `kachel doc guide niri` and `kachel doc guide shell` name no guide, though the guides use both packages
Kind: docs · Weight: low · Ticket: #379 · Issue: none

The guide list gives `kachel/niri` under `services` and the surfaces under `surfaces`, but the guide names `niri` and `shell` do not
exist (E0031). A reader who looks for the package's guide by its name is sent nowhere.

    -- as it is
    kachel doc guide niri  -> error[E0031]: no such guide for kachel doc
    -- as it should be
    the guide names are the package names, or the error names `services` and `surfaces` for them

## 257. A value that glides is only a property, so a program cannot follow a glide of its own value
Kind: missing · Weight: medium · Ticket: #379 · Issue: none

The dim lowers a backlight over two seconds. `~` glides element properties and shader arguments only; a `float` held in a `state`
has no glide, and no source gives its shown value. The brightness has to be stepped by timers (eight `time.after` steps), which
is correct but means one timer per step and the steps are not animated frames.

    -- as it is
    a `state level = 0.4` set to 0.12 jumps; `level ~ Ease(2s)` is E0327 outside a property
    -- as it should be
    a motion on a program value (a source of its shown value) or a glide in `kachel/brightness`, so that the steps are not written by hand

## 258. `kachel test .` prints the warning W0002 for niri once per test, in tests that never use niri
Kind: misleading · Weight: low · Ticket: #379 · Issue: none

With no `NIRI_SOCKET` every test of a package that loads `kachel/niri` prints W0002 on stderr: `kachel test` prints it once per
TEST, not once per run, so a run of 106 unit tests prints 106 warnings that say the niri sources are empty. The warning is not about
the test. Known as #409 in part: the warning about a missing niri is printed once per process there, which does not cover the
once per test of `kachel test`.

    -- as it is
    106 lines of "warning[W0002]: the service `niri` has no backend" in a clean run, one per test
    -- as it should be
    the warning once per run, or only for a test that reads the service

## 259. With `--fake fs=DIR` the settings are read from `DIR/home/user/.config`, not from `XDG_CONFIG_HOME`
Kind: docs · Weight: medium · Ticket: #379 · Issue: none

The settings guide says the file is in the configuration directory (`XDG_CONFIG_HOME`, else `~/.config`), and the test helper sets
`XDG_CONFIG_HOME` to keep tests apart. With a fake file system the lookup goes to the fake home, so a test that writes the file in
its `XDG_CONFIG_HOME` reads nothing. The fake log then shows the write at `/home/user/.config/idle/settings.json`.

    -- as it is
    the fake log: WriteFile /home/user/.config/idle/settings.json, while the test wrote $XDG_CONFIG_HOME/idle/settings.json
    -- as it should be
    the fs guide and the settings guide say that a fake file system replaces the configuration directory too

## 260. A nested record of a settings file must be whole, though the guide says a missing field has its default
Kind: docs · Weight: medium · Ticket: #379 · Issue: none

The settings guide says "each field is optional: a field that the file does not have has its default". That holds for the top level
only. A file `{"mains": {"lock": 20}}` is broken with `$.mains: missing field dim`, so the values fall back to the defaults. Tried
with a record of two levels; the flat record of the package works.

    -- as it is
    the guide's rule for optional fields, and the error for the nested field
    -- as it should be
    the guide says "the top-level fields are optional; a nested record is whole, or its fields need a default in the type"

## 262. `power.blockers()` has no signal, so a watch is a poll, and a rule that needs it early must start it early
Kind: missing · Weight: medium · Ticket: #379 · Issue: none

The programs that keep the machine awake are asked every 5 s while `watch_blockers(true)` is on, and the answer comes after the call.
A dim that waits for the answer has to watch 30 s before it is due, which is a timer that runs while the user is idle, in the
minute before a stage. logind has no signal for its inhibitors, but the guide does not say that the answer lags the watch by up to 5 s.

    -- as it is
    "the answer comes later than the call" and "every 5 seconds"; no bound on the lag, no signal
    -- as it should be
    the bound of the lag (5 s at most), and how a program waits for the first answer without a timer of its own

## 263. The idle guide does not say whether a logind idle block (`systemd-inhibit --what=idle`) stops `idle.longer_than`
Kind: docs · Weight: medium · Ticket: #379 · Issue: none

The idle guide says "programs that keep the session awake are respected" and describes the compositor's inhibitor. A program that takes
a logind block on `idle` is seen by `power.blockers()` and not by the source. Decided: the idle stages treat such a block as a
program that holds the machine awake, the lock included (the unit test shows it for the lock; the headless test covers the dim and the suspend). The guide should say which of the two the source honours.

    -- as it is
    "programs that keep the session awake are respected" (the compositor only, by its description)
    -- as it should be
    the guide names both the compositor inhibitor and the logind block, and says which one `longer_than` honours

## 264. `kachel doc kachel/idle` names a Rust source path of the repository
Kind: docs · Weight: low · Ticket: #379 · Issue: none

The package's own text ends with "The native reads (`kachel-ir/src/idle`) make the watches of the session". A program's reader has no
such path, and the repository's layout is not part of the language's documentation.

    -- as it is
    "The native reads (`kachel-ir/src/idle`) make the watches of the session"
    -- as it should be
    "The watches of the session are made by the runtime" (without the path)

## 265. The inspector has no view of a program's timers: `wait` says only whether one is due within a frame

Kind: missing · Weight: low · Ticket: #379 · Issue: none

A test that shows when a stage wakes (or that it does not) has no list of the timers of the program to read. The inspector guide
names timers only as the condition of `wait` ("no timer of the program is due within a frame"), so an idle program with a timer
that fires in an hour and an idle program with none answer the same. The test reads what the stage does (the lines of the fake
log, the blocker polls in the fake dbus log) instead.

    -- as it is
    no request shows the timers that are set, the count of them, or the time of the next one
    -- as it should be
    a request that lists the timers of the program with the time each is due, or a fake log line for each timer that fires

## 267. The control center's list is cut at the bottom: the name "control" of the panel shows half under the keys line
Kind: bug · Weight: medium · Ticket: #379 · Issue: none

With the keep awake and do not disturb switches, the slider, the level line and the three power rows, the panel's height of
`control_h` (267 px) is too small for the content and the keys line: the panel's name at the bottom edge is drawn cut in
half below the keys line. Nothing says what is cut, and the panel's `lines = 7` does not seem to count the switch row. Seen
in `/tmp/tmp.AeX4W9TV9p/control.png` (opened with the control pill of the bar, at rest, headless, no battery).

    -- as it is
    the panel's height is 267 px; the name "control" is drawn half under the keys line
    -- as it should be
    the panel's height follows its content, or a name or a line that does not fit is shown with an ellipsis, never cut

## 268. `--fake fs` does not give a child process the same fake home directory
Kind: awkward · Weight: medium · Ticket: #367 · Issue: none

The launcher searches file names with `std/proc.run(["find", fs.home_dir(), ...])`. `--fake fs=DIR` makes the Kachel service
read `/home/user` from its fake, but `find` is a real child process and searches the host's `/home/user`, not the fake tree.
The headless file-search test therefore puts a fake `find` executable first on `PATH` and has it return the expected paths.
The services guide describes the fake filesystem and `std/proc` separately, but not this boundary.

    -- as it is
    --fake fs=DIR plus proc.run(["find", fs.home_dir(), ...]) searches the host filesystem
    -- as it should be
    child processes share the fake filesystem, or the guides say that they do not and describe a way to fake their results

## 210. A glyph of an emoji is an empty box, because the bundled font has no emoji and no guide names a fallback font
Kind: missing · Weight: medium · Ticket: #367 · Issue: none

The launcher shows the emoji itself as the sign of its row (`launcher-list-0-sign` holds "👍"). In the headless picture the
glyph is an empty box in the bundled CascadiaMono, so a user would not see what Enter copies. The styles guide and the "Fonts"
section say how a family is named and found, but not whether a text falls back to another font for a character the family
lacks, nor which font has emoji. Kachel cannot show an emoji with the bundled fonts, and the docs do not say so.

    -- as it is
    a text "👍" in the bundled font          -- drawn as an empty box
    -- as it should be
    the docs say that a missing character falls back to a system font, or name a family with emoji that a look can use

## 211. A table that a shell hands over at start cannot be tested from its package, so the test of its entries checked nothing
Kind: awkward · Weight: low · Ticket: #367 · Issue: none

`launcher/commands.kl` keeps the table that `main` hands over with `offer` in a `state` of its package. A `test` in the package
sees the empty table, so a test "the entries of the table" can only assert that the table is empty, and it passed without
testing the expansion of the choices. The fix was a pure `entries_of` that takes the table as an argument, which the test can
call with its own entries. Nothing in the language guide says that a state is empty in a test, or that a test cannot reach
a value that `main` gives at start.

    -- as it is
    pub state table: [Command] = []   -- a test of `entries` sees []
    -- as it should be
    the docs say that a test sees the initial values of the state, or a test can give a state its value

## 212. A process of a file search keeps running after the text has changed, so a fast typist leaves `find` processes behind
Kind: missing · Weight: medium · Ticket: #367 · Issue: none

`files.kl` reads `proc.run(["find", ...])` as a source of the text that is searched, and its comment promises that "a search that
is still running ends when the text changes". The reference of `std/proc` says a run is "Pending until the process exits" and
"starts when first read", and nothing about the run when its source is no longer read. A fake `find` that sleeps 20 seconds
keeps running after the query has changed from `/ab` to `/abc` (checked with `ps`: both processes alive one second later, and
alive after the shell has stopped). There is no call that ends a started process, so the launcher cannot end the superseded
search. The debounce starts a search only after a pause of 150 ms, so a slow typist starts one per pause, and each runs until
the find over the home directory ends.

    -- as it is
    a superseded proc.run keeps its child process until the child exits
    -- as it should be
    a run that is no longer read is ended (and the guide says so), or proc.run takes a handle that can be ended

## 213. `proc.run` gives the whole output only at exit, so "the first 50 results" needs the whole output in memory
Kind: awkward · Weight: low · Ticket: #367 · Issue: none

`std/proc` has `run` (the whole stdout when the process exits) and `lines` (the last `keep` lines, restarted when the process
exits). A file search that wants the first 50 lines of `find` has neither: it keeps all of them, and `lines` gives the last ones,
so it cannot be used. Measured with a fake `find` printing 50 000 paths: the first rows show 294 ms after the last key (the 150 ms
debounce included), and each key of the typing takes 11 to 18 ms. A real `find` over a real home of that size was not measured
(headless runs use the fake), so the numbers say nothing about its time.

    -- as it is
    proc.run(argv, opts)     -- the whole stdout, at exit; proc.lines(argv, opts, keep) -- the last lines
    -- as it should be
    a source of the first `keep` lines of a process, or a line callback while it runs

## 307. A read-only palette installed by Home Manager needs to be a default, not a saved theme choice
Kind: awkward · Weight: medium · Ticket: #381 · Issue: none

The Home Manager module can link a palette into the configuration directory, but `theme palette PATH` writes the user's theme
settings. Running that call at service start would replace a user's choice, and the shell's old built-in choice never read the
module's palette. The shell now discovers `kachel/palette.json` as a fallback only when no explicit palette value is saved;
choosing an empty path remains an explicit return to the built-in theme. Headless tests cover the store symlink, an explicit
user palette across restart, and the unchanged store file.

    -- as it is
    a module-installed palette is ignored unless the agent writes it into the user's theme settings
    -- as it should be
    a module palette is a read-only fallback that the user can override or explicitly clear

## 300. The shell cannot list the names of its settings, so the Home Manager module keeps a copy of them
Kind: missing · Weight: medium · Ticket: #381 · Issue: none

`state.get path=settings` prints `own_now` and `below_now`, but a value that is not set is left out of both, so a record of
all the look settings is never printed. The module's option names are a copy of the type `Own` in `look/look.kl`, and
`tests/module-home-manager.sh` compares the two. Nothing else shows the names a configuration can set.

    -- as it is
    the names of the settings are written twice: in look/look.kl and in nix/home-manager.nix
    -- as it should be
    the shell prints its settings with their types (one line each, also for a value that is not set), and the module reads that

## 301. No guide names the font values that the shell accepts, and the module takes any text
Kind: missing · Weight: medium · Ticket: #381 · Issue: none

A defaults file with `"font": "Sans"` is read, and the settings window says
`defaults file: look.font must be Cascadia Mono or DejaVu Sans, not "Sans"`, with the built-in values in use. The Home Manager
module takes any string for `settings.look.font`, so the error comes from the running shell and not from the evaluation. The
settings guide and the look's file say nothing about the two names.

    -- as it is
    the wrong font is found at run time, and the two allowed names are only in the message
    -- as it should be
    the guide lists the allowed fonts, and the module's option lists them too, so the evaluation stops with the reason

## 302. The keys of the settings window depend on the pane that has them, and the page list shows only some
Kind: awkward · Weight: low · Ticket: #381 · Issue: none · Status: gone with #382 (the line of keys was taken away, `?` lists the keys)

With the pages focused the status line shows Up Down, Enter, Tab, / and Esc. `Left Right` and `r` appear only after Enter
has moved into a page. A guide that lists the keys of the window has to say which pane each key belongs to.

    -- as it is
    a key that works in the window (`r`) is not on the status line at the start
    -- as it should be
    the guide names the key per pane, or the status line shows the keys of both panes at the start

## 303. The control panel's status line shows the keys of the focused part only
Kind: awkward · Weight: low · Ticket: #381 · Issue: none · Status: gone with #382 (the line of keys was taken away, `?` lists the keys)

At rest the control panel shows `Up Down move`, `Enter press`, `Esc close` and `? keys`. `Enter Space`, `Left Right` and
`Home End` appear only when the switches or the slider have the focus, so a reader of the panel does not see them at first.

    -- as it is
    the keys of a part that is not focused are hidden, and no guide lists them
    -- as it should be
    the guide lists every key of the panel, and the status line shows the keys that change the focused part

## 304. The title of the control panel is cut under the status line in the picture
Kind: bug · Weight: medium · Ticket: #381 · Issue: none · Status: fixed in #382 (the title stands whole in the line, in the prompt itself)

Screenshot of `kachel call panels toggle control` on a headless 1920x1044 output: the status line wraps to a second line and
the panel's title `control` is cut at the foot of the panel, half of it under the edge. Picture: `prompt/guide/control.png`.

    -- as it is
    the title is partly outside the panel, and the status line takes two lines
    -- as it should be
    the title is inside the panel, and a status line that does not fit is cut with an ellipsis

## 305. The title of the launcher sits half above the frame in the picture
Kind: bug · Weight: medium · Ticket: #381 · Issue: none · Status: fixed in #382 (the title stands whole in the line, in the prompt itself)

Screenshot of `kachel call launcher open`, headless: the title `run` is on the top edge of the floating frame and cut at its
top. Picture: `prompt/guide/launcher.png`. The same kind of mistake as the title finding 154 was about, found again at another
surface.

    -- as it is
    the title is drawn above the frame, and its top is not visible
    -- as it should be
    the title is on the frame's line, inside the frame

## 306. An unknown panel name is refused without the names that are allowed
Kind: awkward · Weight: low · Ticket: #381 · Issue: none

`kachel call panels toggle zzz` answers `error[E0048]: there is no panel zzz`. The other calls with a name list the values:
`theme mode auto` gives `theme mode is light, dark or toggle, not "auto"`, and `settings open zzz` lists the pages. The panel
names (`control`, `calendar`, `media`) are in no guide.

    -- as it is
    there is no panel zzz
    -- as it should be
    there is no panel zzz; the panels are control, calendar, media

## 310. The guides do not show how a decorative time shader follows power and visibility
Kind: awkward · Weight: medium · Ticket: #364 · Issue: none

The motion guide says a shader that reads `input.time` keeps drawing while visible, and the power guide gives
`power.on_battery()`. It does not show how a shell combines them so a time-based decoration stops both when the computer
is on battery and when the component is absent. A conditional paint-list expression still left the stage's time shader
in the surface's paint binding, even when the static branch was selected; it disturbed the motion test of another surface.
The working pattern is a tree-level branch that mounts `CrtSeam` or `StaticSeam`, so the time shader is absent when the
panel is hidden or the machine is on battery.

    -- as it is
    paint = if shown and not power.on_battery() then [Shader(crt_lines)] else [Shader(static_frame)] end
    -- as it should be
    if shown and not power.on_battery() then CrtSeam {} else StaticSeam {} end

## 311. A live switch between two components of a frame crashes the shell
Kind: bug · Weight: high · Ticket: #364 · Issue: none

A component whose `if` picks one of two components, and whose condition changes while its surface is live, crashes the
shell with `a live node` (the panic is in `crates/kachel-ir/src/signal.rs`). The CRT of the look is such a condition
(`crt` and the power state): `parts/frame.kl` had `if theme.flicker then FlickerFrame {..} else PlainFrame {..} end`. Clicking
the CRT row of the look page, with the sample frame on the page, panics the run. It still panics when the two components
are identical in body and in paint, and when the flicker shader reads no time: the trigger is the switch itself. A switch
that is made at start (the condition already true when the surface opens) does not panic. Without the `if` the run is
fine, and a switch inside one element (`if theme.drawn then TypedTitle {..} else Text {..} end` in a `Row`) does not
panic either. So the tree-level branch of 310 (a component picked by a condition) panics once its condition changes live;
the stage's branch of 310 was not tried live, as the flicker that needs it is gone again.

    -- as it is
    pub component Frame({title, edge = Top, body})
      if theme.crt then PlainFrame {..} else OtherFrame {..} end   -- click the CRT row on a live look page: panic
    -- as it should be
    a branch whose condition changes while the surface is live keeps the same component, and changes its arguments or
    its paint, as the `Title` of a frame does with `if theme.drawn`

The flicker of the CRT (a shader that reads `input.time`) needs such a switch, so it is left out (the CRT is static: lines
and a darkening to the edges). The drawn-in line and title use no switch and run.

## 312. The state of `theme` in the inspector grows with every state of a package
Kind: awkward · Weight: low · Ticket: #364 · Issue: none

`kachel inspect state.get path=theme` answers `{"state": {"look": {...}, "glow": 0, ...}, "derived": {...}}`. The test
`tests/theme-follows.sh` cut the look out with a regex that ended at `},"derived"`, so it broke when the decoration states
were added after `look`. Nothing in the guide says that the state keys of a package follow the first one in the answer.

    -- as it is
    sed -E 's/.*"state":\{"look":(.*)\},"derived".*/\1/'   -- no match once another state follows `look`
    -- as it should be
    the regex ends at the `look` object, or the test asks for the state of `look` alone

## 196. A shader that reads the time did not redraw a floating panel, so the CRT flicker of a frame never showed (fixed by #414)
Kind: bug · Weight: high · Ticket: #364 · Issue: none · Status: fixed by #414

A shader that reads `input.time` keeps its surface drawing, as the styles guide says. On a fake clock this held for a
background and a bar, but not for a `Panel` (the launcher, a `Floating` card, a toast): the panel's `frames` stayed at
their count after `clock.advance by=500`, and its screenshots were equal at 0 ms and at 137 ms, although the shader was in
the tree. That hid the CRT flicker of `parts/frame.kl` on every floating surface. Fixed by #414: the launcher's frames now
rise on mains with the CRT and the full motion, and `tests/decoration-flicker.sh` checks that (with battery, less, none,
nothing open and the default look staying idle). The film strip of the launcher is in
`.agent-notes/m18/pictures/364/flicker-launcher-strip.png`.

Minimal program that reproduced it: one `Panel` in a background, with a 200 px `Box` whose `Shader` reads `input.time`;
`frames` 1 before and after `clock.advance by=500`, where the same shader in a background gave 1 and 33.

    -- as it was
    a Panel whose box reads the time: frames 1 -> 1, screenshots equal
    -- as it is (#414)
    a Panel whose box reads the time redraws as a bar does: frames rise with the clock

## 197. No signal tells a shell that a frame is covered or that the screen is off, so a decoration cannot stop when it is not seen
Kind: missing · Weight: medium · Ticket: #364 · Issue: none

364.md asks that the flicker stands still when it is not seen (covered, screen off). The guides name the surface and its
visibility for the shader ("only while the surface is visible"), but give no program a way to read that state: no
`visible` or `covered` value, no screen-off signal. The part uses the closest proxies: the frame exists only while its
surface is open, and it stops on battery. Covered and screen-off are not done.

    -- as it is
    the flicker runs whenever a frame is open, on mains and with the CRT on
    -- as it should be
    a surface state (visible, covered, screen off) that a component can read, so that a time-driven decoration stops with it

## 269. A `TextField` is always controlled, so a typed password has to sit in a state; the guide does not say so
Kind: awkward · Weight: medium · Ticket: #369 · Issue: none

`TextField` requires `text` and `on_change`. A field whose `text` is a constant "" drops what is typed at once: the inspector's
`type` reply shows the field empty with the cursor at 0. The password dialog therefore keeps its text in a `state` of the package.
The inspector masks it: `state.get`, the tree and the logs show `<secret text>` (inspector guide, "secret = true"), so the rule
"no state holds the password" holds only through that masking. The guide for fields ("styles", "surfaces") does not say that a
field is controlled, nor that a secret field's state is masked.

    -- as it is
    TextField { id, text = "", on_change = ... }  -- typed text is dropped; a `text` state must hold it
    -- as it should be
    the guide says that a TextField is controlled by `text` and `on_change`, and that a secret state is masked everywhere

## 270. There is no way to put a new text on the clipboard, so "a click copies" cannot be built
Kind: missing · Weight: medium · Ticket: #369 · Issue: none

`kachel/clipboard` offers `put(id)` for an entry of its history, and nothing that puts a text the program has made. The network
page's details (address, gateway, DNS, speed, band) are meant to copy on a click. Without a call for a new text they are shown
only, and the copy is left out.

    -- as it is
    clipboard.put(id)          -- an entry that is already in the history
    -- as it should be
    clipboard.copy(text)       -- a text the program has, on the clipboard (with the secret marker when it is a secret)

## 271. The guide does not say what makes a saved connection read-only, so the "system manages it" line cannot be tested
Kind: unclear · Weight: medium · Ticket: #369 · Issue: none

`kachel/network` has `Access` with `ReadOnly(reason)` for "a connection that only an administrator may change or that another
program made". The guide gives no rule for it. A saved connection with `connection.permissions = ["user:someone"]` in the fake
still reads as `MayChange` (the page keeps its "forget" button). The page shows the reason when `access` is `ReadOnly`, but no
headless run reaches that branch.

    -- as it is
    ReadOnly(reason)  -- "for a connection that only an administrator may change or that another program made"
    -- as it should be
    the guide names the NetworkManager property (or the flag) that makes a connection read-only, with an example

## 272. `connections()` of `kachel/network` is public and gives the saved connections with their settings paths, but the guide does not name it
Kind: unclear · Weight: medium · Ticket: #369 · Issue: none

`kachel query symbols kachel/network` lists `pub fn connections(): [Connection]` with `id` (the settings path), `name`, `kind`
and `active`. The guide's "What it gives" lists `vpns()` and `networks_on(adapter)` and no list of the saved Wi-Fi connections. A
page that lists them, and reads "connect by itself" with `read_profile` and `save_profile`, is built on this function only because
the symbols were searched.

    -- as it is
    the guide: saved VPNs (`vpns()`), Wi-Fi networks in range (`networks_on`); no saved Wi-Fi list
    -- as it should be
    the guide names `connections()` with `ConnKind` and says how to get the path of a saved Wi-Fi connection

## 273. The `dbus` guide sends its reader to repository paths (`crates/`, `tests/golden/`)
Kind: awkward · Weight: low · Ticket: #369 · Issue: none

The section "The OpenVPN import" of `kachel doc guide dbus` names `tests/golden/run/network_openvpn` and
`crates/kachel-cli/tests/network_vpn.rs` as the place where the fake is shown. A reader who has only the binary cannot open them.
This is the same kind of finding as 264, in another guide.

    -- as it is
    "`tests/golden/run/network_openvpn` and `crates/kachel-cli/tests/network_vpn.rs` show it"
    -- as it should be
    the fake shown in the guide itself, with its run, and no repository path

## 274. A settings page with no rows of its own draws an empty list with its cursor pill
Kind: bug · Weight: low · Ticket: #369 · Issue: none

`Rows` in `settings/settings.kl` draws a `parts.List` of the page's settings. A page with `own_rows = false` and no settings (the
network page, whose content is `below`) gets an empty list that still draws the cursor pill at row 0: a band across the page,
under its first line. Fixed with one condition in `Rows` (`or len(current_page.settings) == 0`), which is a change of a shared
file; the fix is named in the report.

    -- as it is
    if current_page.own_rows then Column {} else parts.List { items = [] ... }
    -- as it should be
    a page without rows draws no list (the condition above)

## 275. The numbers 265 to 268 of the findings were already used when this ticket began
Kind: awkward · Weight: low · Ticket: #369 · Issue: none

The order gives the range 265 to 279 for #369. Findings 265 to 268 were already written by other parts (the inspector's timers,
the control list's cut, the `--fake fs` home, and the inspector's panic). This part's findings start at 269 to avoid them.

    -- as it is
    the order: "Findings 265 to 279"; FINDINGS.md already has 265 to 268
    -- as it should be
    the ranges of the orders do not overlap the numbers in use

## 276. The title of the password dialog is cut by the edge of its floating frame
Kind: bug · Weight: medium · Ticket: #369 · Issue: none · Status: fixed in #382 (the title stands whole in the line, in the prompt itself)

In the password dialog (a `Floating` in the centre) the title "Office" sits half above the frame's top edge, so its upper half is
cut; the frame's line runs through the text. It is the same fault as 209 (attached panels) and 224 (bottom frames), in a floating
surface. Not fixed here: the frame is shared.

    -- as it is
    Floating { title = "Office", spot = Centre, ... }  -- the title is cut at the top of the frame
    -- as it should be
    the title is inside the frame, as the other floating titles are

Again: the details of a polkit question (`polkit/dialog.kl`, #382) show the title of the dialog cut at its top in the picture `.agent-notes/m18/pictures/382/polkit-details-by-keys.png`, as here.

## 277. The shake of a field is written twice: in `polkit` and in `network`
Kind: awkward · Weight: low · Ticket: #369 · Issue: none

`polkit/polkit.kl` has `shake_from` and the steps of a shake; `network/state.kl` has the same two pieces for the password field.
"Reuse before you build" says it belongs in `parts/`, and moving it means changing `polkit`, which another part owns. Left as two
copies for now.

    -- as it is
    polkit: nudge, shake_steps, shake_from ; network: nudge, shake_steps, shake_from
    -- as it should be
    one shake in parts/ that both take

## 278. A wrong password cannot be tested headless: NetworkManager's reason 7 comes from a device state signal, timed by the fake
Kind: missing · Weight: medium · Ticket: #369 · Issue: none

`kachel/network` gives `Password` with "wrong password" for reason 7, which it reads from the device's state change after the
activation is accepted. The fake's `AddAndActivateConnection` answers at once with an accepted path; a `signal` event of the device
would have to come after the join started, at a time the test does not know. So the shake of a wrong password and its words
("wrong password" in the dialog) are in the rules and the code, but no headless run shows them.

    -- as it is
    the fake: events happen at a fixed time from the start; a join starts at a time the test does not choose
    -- as it should be
    a fake event that waits for the next call, or a fake answer that carries the reason

## 279. A call on a property does not change the property in the fake, so a test cannot see the radio follow a press
Kind: missing · Weight: low · Ticket: #369 · Issue: none

`Properties.Set` of `WirelessEnabled` is answered, and the log shows the call. The fake's property keeps its value: only a `set`
event changes it (dbus guide, "A call never changes a property"). So the Wi-Fi row stays "on" after a press that asked for "off",
and the tests check the call in the fake log, not the row.

    -- as it is
    a call to Set: answered, the property unchanged; the row shows the old state
    -- as it should be
    the fake takes the value of a Set as the next state, as an option of the interface (the guide says it does not)

## 280. A package that a shared file imports is looked up in the folder of the program that loads it, so `arrange` could not import `bluetooth` for the lock screen
Kind: awkward · Weight: medium · Ticket: #370 · Issue: none

`arrange/modules.kl` is shared by the shell and by the lock screen (`lock/main.kl` imports `arrange`). A `import "bluetooth"` in it
works for the shell, where `bluetooth/` is next to `main.kl`, and fails for the lock: `error[E0207]: unknown package bluetooth`, looked for
in `lock/bluetooth`. The guides say that an import names a package of the project, not from where it is written. The fix was to
import the library `kachel/bluetooth` in `arrange` and read the adapter there, which duplicates the rule of the part (shown when an
adapter is on). Nothing in the docs says which folder a package of the project is found in when one program loads another's file.

    -- as it is
    arrange/modules.kl: import "bluetooth"   -- unknown package for lock/main.kl
    -- as it should be
    the docs say that an import of a project package is found from the program's root, so a shared file is to import only `kachel/...`, or a package is found from the file that imports it

## 281. The `known` field of a Bluetooth device is not explained, so the panel cannot say which devices are paired
Kind: missing · Weight: low · Ticket: #370 · Issue: none

`kachel doc guide bluetooth` lists `known` among the fields of a `Device` and says that `devices()` gives "the paired devices of all
adapters, and the blocked ones that are not paired". It does not say what `known` is: paired, known to BlueZ, or something else. The
panel is to list the paired devices, so it would need that filter. It lists every device that `devices()` gives for now, so a blocked
device that is not paired also shows as a row. A check against a real device is not done (the tests run on fakes).

    -- as it is
    a Device is {id, adapter, name, icon, kind, address, known, connected, trusted, blocked, busy, battery, signal}; known is not described
    -- as it should be
    the guide says what `known` means, and whether devices() lists an unpaired device that is not blocked

## 282. A list row has one colour for its note, so a battery below 15 per cent cannot be shown in the warning colour
Kind: missing · Weight: low · Ticket: #370 · Issue: none

The panel's rows of `parts.List` take a `note` text, drawn dim. The brief asks for the battery of a device as the note, in the warning
colour below 15 per cent. A row has no colour of its own for its note, and `RowItem` does not take one, so the note stays dim and the
low battery is the same as the others. A part that wants a coloured note needs a row option (or a `Text` in a row of its own).

    -- as it is
    parts.List items = {id, name, note}: the note is always dim
    -- as it should be
    an item may give the colour of its note (or the list takes a `note_color` per row), so a warning can show in a row

## 283. Opening a panel has no call of its own: `panels` offers only a toggle, so `kachel call bluetooth open` can only toggle
Kind: missing · Weight: low · Ticket: #370 · Issue: none

`panels.toggle_focused(name)` is the only call that opens a panel by name on the focused monitor, and it closes the panel when it is
open. The brief names `kachel call bluetooth open`, which must open the panel and leave it open when it is already open. The part
offers `open` as a toggle for now. What a call of `open` does to a panel that is open on another monitor is not in the docs either.

    -- as it is
    panels.toggle_focused("bluetooth") -- a second call closes the panel
    -- as it should be
    panels.open_focused(name) that opens it, or does nothing when the panel is open there

## 284. A D-Bus method of a fake answers at once, so BlueZ never asks the agent during a pairing that the page starts, and that pairing cannot be shown headless
Kind: missing · Weight: medium · Ticket: #370 · Issue: none

A device's `Pair` is a method call that BlueZ answers only after the agent has confirmed the code (`RequestConfirmation` and the
others come first, and the call ends with the answer). A fake method answers with its `answer` as soon as it is called, so the
fake's `Pair` succeeds before any call event of the agent can come, and the question never shows. The pairing that another device
starts is the one the tests can drive (the page lets devices pair, then a call event of the agent arrives). The docs do not say
that a fake method cannot wait for a later event, so a pairing "from the page" has no headless test here.

    -- as it is
    a fake method with "answer" is answered at once; a pairing that starts with Pair skips the agent's question
    -- as it should be
    the fake can answer a method when a later event says so, or the docs say that a pairing from the page is tested on a real device only

## 285. The `after_ms` of a fake's events counts on the clock fake, which stands still until `clock.advance`, and the guide only says that the clock ends a run
Kind: awkward · Weight: medium · Ticket: #370 · Issue: none

`kachel doc guide dbus` shows events with `after_ms` and says that "the clock ends the run after two seconds", but not what moves the
time of the events. With `--fake time=clock.json` the events of the D-Bus fake did not come in real time: the first one at 1.5 s came
at once, and those at 3 s and 4 s came only after `insp clock.advance by=4000`. Found by tracing the log; the test now advances the clock
before it waits.

    -- as it is
    events with after_ms, and the clock ends the run; the time of the events is not named
    -- as it should be
    the guide says that the events run on the clock fake, and that a test moves it with `clock.advance` (or that they run in real time)

## 286. Each package that the lock screen shares needs a symlink in `lock/`; a new package without one shows as an error inside a shared file
Kind: awkward · Weight: low · Ticket: #370 · Issue: none

`lock/` holds symlinks (`lock/settings -> ../settings`, and so on) for the shared packages that the lock screen loads. A new package
of the shell, here `bluetooth/`, is missing there, and the lock fails with `unknown package bluetooth` reported in the shared
`settings/bluetooth.kl`, not in `lock/`. The fix is one symlink, but nothing in the docs says it is needed, and the error points at
the wrong file. (See also 280: a shared file cannot import a package of the project by name.)

    -- as it is
    lock/settings/settings.kl:9:8: error[E0207]: unknown package `bluetooth`, looked for in lock/bluetooth
    -- as it should be
    the docs say that each shared package needs a link in the lock folder, and the error names the lock folder's missing link

## 287. A program cannot open a panel from the control center, because the panel's content imports the control center, so the tile's `m` opened the page instead
Kind: missing · Weight: low · Ticket: #370 · Issue: none

The brief says the Bluetooth tile's `m` or `›` opens the Bluetooth panel. Opening a panel needs the panels, and the panels import the
control center, so the control center cannot call them (an import cycle). The Wi-Fi part solves it with a counter: the tile bumps
`request`, and `main.kl` watches the counter and opens the panel on the focused monitor. The Bluetooth tile does the same, so its `›` and
`kachel call bluetooth open` open the panel, and `tests/bluetooth-panel.sh` checks the `›`.

    -- as it was
    control/tiles.kl: more("bluetooth") opened the settings page "bluetooth", the same for every tile
    -- as it is
    more("bluetooth") bumps bluetooth.request; main.kl opens the attached panel "bluetooth" on the focused monitor

## 290. The audio guide does not say which stream records from the microphone, so the shell has to find the field by trial
Kind: missing · Weight: medium · Ticket: #371 · Issue: none

The sign of the sound shows a dot while a program records from the microphone. The audio guide says that `stream_device`
gives "the microphone that a recording one records from", and it never names the field that tells a recording stream. The
type of a stream has `recording: bool`, and its `listens` field is named in the guide; `recording` was found only from the
error of `kachel check` that lists the fields. The guide gives no way to tell the two apart in its text.

    -- as it is
    a stream of `audio.streams()` ("a recording one"), the field is not named
    -- as it should be
    the guide names the field (`recording`), and says what a stream that both listens and records is

## 291. The default microphone is `audio.microphone()`, which the audio guide does not name
Kind: missing · Weight: low · Ticket: #371 · Issue: none

The guide lists `output()` and `microphones()`, and the sorted list of the microphones, but not the reader of the default
microphone. `audio.microphone()` exists and returns `Option[Device]`, as `output()` does; it was found by trying it with
`kachel check`.

    -- as it is
    output() is named; microphone() is not
    -- as it should be
    the guide names microphone() next to output()

## 292. The fake clock of a headless run is moved only by the inspector, so the events of a fake audio file never come in real time
Kind: awkward · Weight: medium · Ticket: #371 · Issue: none

The audio guide says the events of the fake file "replace what they name when its time comes on the fake clock
(`--fake time=FILE`)". The test first waited in real time (`wait_until`) for an event at 4 s and saw none: the clock of the
run is moved only by `clock.advance`, which the control center's tests use as well. Waiting for a change takes a real
10 seconds and shows nothing; the guide does not say that the fake clock is manual.

    -- as it is
    events come "when its time comes on the fake clock"; the clock is not said to be moved by the test
    -- as it should be
    the guide says that the fake clock stands still until `clock.advance` moves it, and that the events follow the advance

## 293. A row's name is cut with an ellipsis only when its parent has a width; in a column without one the text sets the width and runs out of the panel
Kind: awkward · Weight: medium · Ticket: #371 · Issue: none

`parts.RowItem` gives the name `grow = 1, min_width = 0px, shrink = 1`, and the list comment says a name too long for its
row is cut with an ellipsis. A list inside a `Column` and a `Box` that have no width gets the natural width of its longest
name (457 px for a 60-character name), so the row is as wide as the text and the name is not cut. The panel reached this
by a wrapper that had no width; with `width = px(inner_w())` on the wrapper and on the column the name is cut. The list
comment does not say that its parent must have a width.

    -- as it is
    Column { List { items = [ a name of 60 characters ] } }   -- the row is 457 px, not cut
    -- as it should be
    the list takes the width it is given (its `width`), or the comment names the parent's width as the condition of the cut

## 294. `kachel test DIR` on a folder inside the project reports the missing packages as E0317 in the test blocks
Kind: awkward · Weight: low · Ticket: #371 · Issue: none

`kachel test .` in the package root compiles the whole package. `kachel test sound`, run on one package folder, makes that
folder the root, so `import "theme"` and `import "parts"` in its files are unknown (E0207). The same run then reports
`float(theme.sizes.frame_pad)` in the test blocks as E0317 "cannot infer the type", which names the size, not the package.
The control center's tests fail in the same way under `kachel test control`. The first error is the one that matters and it
is not the first line of the output in the test blocks.

    -- as it is
    kachel test sound  -> E0207 unknown package `theme`, then E0317 on float(theme.sizes.x) in the tests
    -- as it should be
    the run names the package that cannot be found (and the folder it looked in), and does not report the cascade

## 295. A new shared package must be linked into `lock/` by hand, or the lock screen does not start
Kind: missing · Weight: medium · Ticket: #371 · Issue: none

`lock/` holds symbolic links to the shared packages (`arrange`, `settings`, `theme`, and the others): the lock is a program
of its own that reads them. A package that a shared package imports (`sound`, from `arrange` and `settings`) must be in
`lock/` too, or the lock fails with E0207 in the files of those packages, at the start. No text in the docs says that the
links are needed, and nothing in the project checks it.

    -- as it is
    a package imported by arrange/ or settings/ must also exist in lock/; the lock does not start without it
    -- as it should be
    the docs (or `kachel check` for a program of the project) say that the lock takes every shared package by its own link

## 296. A settings page with its own rows has no key path for its controls: the keys of the window move the list of rows only
Kind: missing · Weight: high · Ticket: #371 · Issue: none

The sound page draws its programs, cards, ports and balance itself (`own_rows = true`), as the bar page does. In
`settings/settings.kl` the focus and the keys of the window move over `current_page.settings`, which this page leaves empty,
so no key reaches its sliders, its mutes or its choices. The page is reachable by the mouse and by `kachel call settings open
sound`, and its headless test uses the mouse only. The rule "by keyboard alone" is not met for this page. I did not find a
documented way for a page of its own to take the keys, and I did not read a guide for settings pages; this is from the code.

    -- as it is
    a page with own_rows gets no keys for its content; its controls are mouse-only
    -- as it should be
    a page of its own gives its content a focus and takes the keys it asks for (the docs name how)

Resolved in the follow-up to #371: the sound page has a key hook (`sound_key`, as the bar page has `arrange_key`), a cursor over its items, and tests/sound-page-keys.sh runs it with the keyboard alone.

## 330. `kachel call --pid` finds only the default socket, so a headless shell with `--inspect-socket` needs `--socket`
Kind: awkward · Weight: low · Ticket: #382 · Issue: none

A headless shell started with `--inspect-socket PATH` has its socket at PATH. `kachel call --pid PID` looks for
`$XDG_RUNTIME_DIR/kachel/PID.sock` and answers E0011 "no inspector socket", while `kachel call --socket PATH` works. The help
of `call` says that `--pid` finds the socket by the id and names `--socket` as the other way, but it does not say that the
two places differ for a headless run. The measurement of a running shell (`measure.sh --session`) takes `MEASURE_SOCKET` for
that reason; I found it by trying, not in the docs.

    -- as it is
    call --pid PID: E0011 for a headless run with --inspect-socket; call --socket PATH: works
    -- as it should be
    the help of call (or the inspector guide) says that --pid reaches only the default socket, and names --socket for a run with --inspect-socket

## 331. A headless run without `--inspect-socket` and with `--fake time` ends at once with status 0, and no socket appears
Kind: awkward · Weight: low · Ticket: #382 · Issue: none

The inspector guide says a shell's socket opens "at `$XDG_RUNTIME_DIR/kachel/PID.sock` or at `--inspect-socket`". Started headless
with `--fake niri=... --fake time=...` and no `--inspect-socket`, the run printed the D-Bus warning W0021 and ended with status 0
within three seconds; the directory `kachel/` under `XDG_RUNTIME_DIR` stayed empty. With `--inspect-socket` the same run stays
up. I did not find out why it ends; the guides do not say that a run without `--inspect-socket` ends, or when.

    -- as it is
    headless, --fake time, no --inspect-socket: ends at once, status 0, no socket, no error
    -- as it should be
    the inspector guide says that the run ends without --inspect-socket on a fake clock (or the run stays up for its socket)

## 332. A headless run measures its rest without the timers of the real clock: the fake clock stands still, and the real clock refuses `clock.advance`
Kind: missing · Weight: medium · Ticket: #382 · Issue: none

The measurement of the shell (`measure.sh`, #382) is to run headless with the fakes the order names, and the clock among them.
With `--fake time` the clock moves only by `kachel inspect clock.advance`, so at rest no timer of the real clock runs: the rest
rows show the shell without its real timers (the bar's clock minute, the idle checks). Without `--fake time` the clock is real,
and a calendar opened headless draws its frames in real time (3 frames before, 88 after one real second), but
`kachel inspect clock.advance` is refused there with E0014. No guide says whether a headless run on a real clock can be measured
in the same way as a session, or which fakes it needs to stay off the real services. The rest figures are therefore labelled
in the output as not the figures of a session.

    -- as it is
    a headless rest figure without the real clock's timers; on a real clock the panel moves in real time but cannot be advanced
    -- as it should be
    the guides say how to measure a headless shell on a real clock with its fakes (or that the fake clock is the only headless measure)

## 333. A tree's `frames` count is per surface: a total of the frames the shell drew has to be added up from every surface
Kind: awkward · Weight: low · Ticket: #382 · Issue: none

The tree gives `"frames"` on each surface (`background-DP-1`, `bar-DP-1`, `panel-1`), and the counts of the surfaces differ. A
measurement of what the shell drew over a window has to read the tree before and after every change and add up the counts
itself; a surface that is removed would take its count with it, and the tree does not say which surface is new. The inspector
guide says `frames` "counts the frames presented" for a tree, not for the shell.

    -- as it is
    frames per surface; the total of the shell is the sum the caller makes
    -- as it should be
    the tree (or `wait`) gives a total of the frames of the shell next to the per-surface counts, or the guide says that the sum is the caller's

## 334. A headless run with a fake clock but without a fake niri talks to the niri of the session, and its `inspect wait` never ends
Kind: awkward · Weight: medium · Ticket: #382 · Issue: #420 · Status: the same as 345

Tests of the tray (`tray-menu-keys`, `tray-menu-mouse`, `tray-tip-cut`, `tray-tooltip`) start a headless shell with the fake clock and
no `--fake niri`. With `NIRI_SOCKET` and `WAYLAND_DISPLAY` set from the session, the shell connects to the real niri; on the
fake clock `kachel inspect wait` then never ends, and the test hangs. I did not find in the guides I read that a run
without `--fake niri` reads the variables of the session. The variables must be unset by hand (`tests/lib.sh` or the environment). The
measurement script unsets them itself in its headless mode.

    -- as it is
    headless, fake clock, no fake niri, NIRI_SOCKET set: the shell uses the real niri; `inspect wait` hangs
    -- as it should be
    a headless run does not connect to a niri of the session (or the guide says that it does, and how to stop it)

## 320. The PIN and the passkey of a pairing are typed in a plain field, so the code is in the tree and in the state while it is typed
Kind: bug · Weight: high · Ticket: #382 · Issue: to be opened by the main session · Status: fixed in #382, a mistake of the prompt and not of Kachel

`parts.Field` hides its text only with `secret = true`, and that defaults to false. The code field of a pairing (`bluetooth/questions.kl`,
`TypeCode`) did not set it, so `kachel inspect --json tree`, `find` and `state.get path=bluetooth` held the PIN or the passkey while
it was typed. The pairing test (`tests/bluetooth-pairing-kinds.sh`) types a PIN and checks that BlueZ gets it, but no output for it.
Fixed: `secret = true` on the code field. `tests/stage-passwords.sh` checks each place while the secret is typed and after it went.

    -- as it is
    text="7391508" in the tree, in `find` and in `state.get path=bluetooth` while the code is typed
    -- as it should be
    the code shows as dots, and no output, state, log or file holds it

## 321. The settings page of the network has no key that reaches its controls
Kind: missing · Weight: high · Ticket: #382 · Issue: none

The page has no settings of its own (`own_rows = false`), so Up and Down move over nothing. "connect by itself" and forget of each
saved network, the WPA and open kind, and the name and the password of a hidden network (or its join) were mouse-only: after Tab
and Down, Return and typing reached no field. The keys of the window (`settings/settings.kl`, `press_key`) have a
hook for the pages that have a cursor (the bar and the sound page). Fixed: `network_key` in `settings/network.kl` gives the page a
cursor over its controls, in the order they are drawn; a field is mounted with `autofocus` while the cursor is on it. Tested in
`tests/network-page.sh` (keyboard block, which failed first with 9 checks failed).

    -- as it is
    Tab, Return, Down, End, Up and typing on the page change nothing; the name is typed nowhere
    -- as it should be
    the controls of the page take the keys as the sound page does, with the cursor on the one that Enter presses

## 322. The details of a polkit question cannot be opened by the keys
Kind: missing · Weight: medium · Ticket: #382 · Issue: none

The details were a `Box` with an `on_click`, drawn above the password field. The surfaces guide says Tab stops at every element with
`on_click`, in the order of the tree, so Tab from the field reached "refuse" and never the details; and the box had no `focused`
look, so the focus could not be seen on it either. Fixed: a `parts.Button` (which has the focus look) placed after the field, so that
Tab from the field reaches it. `tests/polkit-keys.sh` opens the details with Tab and Return.

    -- as it is
    Tab from the password field goes to "refuse"; the action id is not reachable without a click
    -- as it should be
    Tab from the field reaches "details"; Return shows the action id

## 323. After Tab, the error of a field that has no focus tells the reader to send Tab
Kind: awkward · Weight: low · Ticket: #382 · Issue: none

`kachel inspect ... type` on a settings window that has no field focused answers "no TextField has the focus: click the field or send
Tab first". In the settings window Tab moves between the pages and the settings (the keys of `settings/settings.kl`), so the hint
leads the reader to a page, not to the field. The hint is from the binary, and it is right for a dialog only.

    -- as it is
    E0025 "click the field or send Tab first", after Tab moved the window to its pages
    -- as it should be
    the hint names what moves the focus there (a click, or the element's own key), or says that the window has none

## 324. A page that moves its own cursor cannot draw the focus ring on a `parts.Button`
Kind: missing · Weight: low · Ticket: #382 · Issue: none

`parts.Button` draws the focus line only when the keyboard focus has the element (`focused = {...}`). A page whose keys move a cursor of
its own (`network_key`) has no way to show which button it has, as the slider does with its `current` flag. Added: a `current = false`
flag on `parts.Button` (`parts/dialog.kl`, a small change to a shared part; the default paint is the same as before).

    -- as it is
    the ring of a button is the focus of the window only
    -- as it should be
    a button takes `current = true` and draws the same ring

## 325. The status line of the network page lists keys that do nothing there, and leaves out Enter
Kind: awkward · Weight: low · Ticket: #382 · Issue: none · Status: gone with #382 (the line of keys was taken away, `?` lists the keys)

The line of the keys of a page with no settings of its own is the generic one (`keys_now` in `settings/settings.kl`): "Left Right change"
and "r reset" stay on the page, where neither does anything, and "Enter choose" is missing although the page now takes it. Not changed
here: the status lines belong to another part of `prompt` (the order says so); the picture is `.agent-notes/m18/pictures/382/network-keys-name.png`.

    -- as it is
    Up Down move, Left Right change, r reset, Tab pages, Esc back
    -- as it should be
    the line of the page's own keys: Up Down move, Enter press, Tab pages, Esc back

## 326. A headless run does not keep a saved change of a NetworkManager connection, so the page shows the old value
Kind: missing · Weight: low · Ticket: #382 · Issue: none

`fakes/network.json` answers `GetSettings` from a fixed profile, and it records an `Update` call without storing it. Pressing "connect by
itself" sends `autoconnect = false` (seen in the fake log), but the label stays "on", so a test can only read the call, not the page
after it. The guide of the fakes does not say that a write is kept or not.

    -- as it is
    the label after a press is still "on"
    -- as it should be
    the fake keeps a written profile, or its guide says that a write is only recorded

## 327. A fake cannot show that polkit's helper got the password, only that the shell keeps it out
Kind: missing · Weight: low · Ticket: #382 · Issue: none

The password of a polkit question goes to the helper on its standard input (`fakes/polkit-helper.sh` reads it with `read`), and no fake
records that input. `tests/stage-passwords.sh` can therefore show that the secret is in no output, state, log or file, but not that the
helper received it. The test says so; the polkit test checks the words of a wrong password instead.

    -- as it is
    no fake records the answer the helper reads
    -- as it should be
    the fake log has the answer, or the helper's guide names where it is recorded

## 340. A child of a row is not shrunk below its natural width unless it sets `min_width = 0px`, so the root of a window stretches past the window
Kind: awkward · Weight: high · Ticket: #382 · Issue: none

The settings window's body is a `Column` in the root row of the window. With only `grow = 1, shrink = 1` it kept its natural
width (727 px in a 720 px window) and nothing clipped it: the children of the body overflowed the window. The styles guide
says `shrink` is the flex factor, but not that the minimum of a child is its natural width. The `Scroll` of the page needed
`min_width = 0px` for the same reason.

    -- as it is: the body has grow = 1, shrink = 1, min_height = 0px, and is 727 px wide in a 720 px window
    -- as it should be: the guide says that a child's minimum width is its natural width, and that min_width = 0px lets it shrink

## 341. A `Text` with `max_width` in a column sets the column's width, so a long name pushes the whole page wider than its pane
Kind: docs · Weight: medium · Ticket: #382 · Issue: none

The styles guide explains that a line in a `Row` is cut with an ellipsis when the text sets `min_width = 0px` and `shrink = 1`.
It does not say what happens in a `Column`: there the text's natural width (up to its `max_width`) becomes the column's
natural width, and the column's parent takes it. The program names of the sound page (60 characters, `max_width = 520px`)
made the page 457 px wide in a 450 px pane. Fixed by `min_width = 0px` on the window body; the names are not cut.

    -- as it is: a Text in a Column has no way to follow the width of its parent
    -- as it should be: the guide says which widths a Column gives its children, and how a long text in a Column is cut

## 342. The inspector's bounds of a `Text` are its box, not the glyphs, so a right-aligned text cannot be checked by bounds
Kind: missing · Weight: high · Ticket: #382 · Issue: none

A `Text` with `width = 56px` reports `bounds.w = 56` whether its glyphs are at the left or at the right of the box. The length
of the media panel ("3:20") was drawn 26 px short of the panel's right padding while its bounds ended exactly there. The
test had to read the pixels of a screenshot (`tests/ink.py`). The scene JSON has no natural width of a text.

    -- as it is: `tree` gives the box of a text, `computed.width` the width the text was given
    -- as it should be: a `computed` value of the text's measured width, so a test can see where the glyphs end

## 343. There is no built-in that turns a `range` into an array
Kind: missing · Weight: low · Ticket: #382 · Issue: none

The language guide says `range(a, b)` is a `Range`, and that `for` takes its ints. `array.map(range(...), ...)` is E0301
("expected [a], found Range"). The only way I found to build an array of ints or of pieces is a `while` loop over a `var`.
`append(xs, v)` exists; a `range` conversion would make the loop unnecessary.

    -- as it is: let out: [string] = []; var k = 0; while k < n do out = append(out, ...); k += 24 end
    -- as it should be: array.from_range(range(0, n)) or a documented equivalent

## 344. The notifications package cannot import the panels to see whether its panel is open, so the toasts take the state as a prop from `main.kl`
Kind: docs · Weight: medium · Ticket: #382 · Issue: none

`panels` imports `panels/notifications.kl`, which imports the notifications package; a direct import from the notifications
package of `panels` would be a cycle (E0205). I did not read the notifications guide for this, so I do not know whether it
names a way. I passed `panel_open = panels.is_open("notifications", o.name)` from `main.kl`.

    -- as it is: no documented way for two packages that a panel table joins to know each other's state
    -- as it should be: a guide that says the host passes the state down, or a place for shared state

## 345. A headless run without `--fake niri` connects to the niri of the real session, and its `inspect wait` never ends
Kind: bug · Weight: high · Ticket: #382 · Issue: #420

A shell started with `kachel run --headless --inspect-socket S --fake time=F` (no `--fake niri`) found the real session's
`NIRI_SOCKET` and `WAYLAND_DISPLAY`, and the tray tests then hung: `inspect wait` waits for a real session. The coordinator
found this and env.sh now unsets both variables. I did not read the surfaces guide for what `--headless` promises.

    -- as it is: a headless run without a fake niri uses the niri of the session
    -- as it should be: a headless run without a fake niri has no niri of the session

## 346. `kachel test .` prints two warnings on every run: the JIT note of `std/fs` and the missing D-Bus connection
Kind: tooling · Weight: low · Ticket: #382 · Issue: none

`kachel check .` is silent; `kachel test .` prints `W0011` (the JIT does not compile a service of the standard library
outside a session) and `W0021` (no D-Bus connection) before its count of passed tests. The tests do not use either service,
so the warnings look like failures to a reader.

    -- as it is: two warnings before "312 passed, 0 failed"
    -- as it should be: the tests of a package that has no D-Bus do not warn about it

## 347. A parenthesised `if` expression needs `end`, and the error names `)` rather than the missing keyword
Kind: docs · Weight: low · Ticket: #382 · Issue: none

`pub derived lines: int = rows_count() + (if len(devices) == 0 then 1 else 0)` is E0101 "expected `end`, found `)`" at the
closing parenthesis. The guide shows `if ... then ... else ... end` as the form of the expression, so it is my error, but the
message does not say that an `if` expression always ends with `end`.

    -- as it is: expected `end`, found `)`
    -- as it should be: "an if expression ends with `end`: add it before the `)`"

## 349. The test of a fake whose file has no `services` key reads the same as one with no services, and the `no-services` fake name does not say so
Kind: docs · Weight: low · Ticket: #382 · Issue: none

`fakes/no-services.json` has `{"services": {}}`. Used as `--fake dbus=`, it makes the notifications empty; the name suggests
that the D-Bus is absent, which it is not. I used it for the empty notifications page.

    -- as it is: the name of a fake says what it lacks
    -- as it should be: the guide of the fakes lists what an empty services map does

## 350. A component cannot ask for the scale of the output it is drawn on, so an icon is looked up for the largest one
Kind: missing · Weight: low · Ticket: #382 · Issue: none

`icons.find(name, size, scale)` and `tray.file(item, size, scale)` need a scale, but nothing tells a component on which output its surface
is. Every call of the shell passed `1.0`, so the icons were blurred on a scaled output, and no check or test of the stage saw it. The
detour is `parts.icon_scale`, the largest scale of `niri.outputs`: sharp everywhere, and a smaller output scales the file down.

    -- as it is
    icons.find(app, 18, parts.icon_scale)   -- the largest scale of all outputs
    -- as it should be
    icons.find(app, 18)                     -- the scale of the surface that draws it

## 351. `state.get` takes an argument that it does not know and says nothing: `name=crt` answers the whole state
Kind: awkward · Weight: medium · Ticket: #382 · Issue: #421

`kachel inspect state.get path=theme name=crt` looks as if it asked for one value. It answers every state and derived value of the package,
with status 0 and no warning. Seven checks of the stage searched that answer for `true`, `false` or `0`, so they passed whatever the value
was. `tests/lib.sh` now has `value_of PACKAGE NAME`, which takes the value out of the answer.

    -- as it is
    state.get path=theme name=crt      -- the whole package, status 0
    -- as it should be
    state.get path=theme name=crt      -- the one value, or an error: `state.get` does not take `name`

## 352. The content of a `Scroll` grows as wide as its longest text asks for, and is cut at the edge without a word
Kind: awkward · Weight: medium · Ticket: #383 · Issue: none

A list in a vertical `Scroll` with `shrink = 1, min_width = 0px` on its names cuts a long name with an ellipsis only when something
outside of it holds its width. With one long name of a network every row grew to 376 px in a panel of 312 px, so the notes of all rows
were cut at the right; no warning says that the content is wider than its `Scroll`. The tests had a long name, but looked only for
its text.

    -- as it is
    Scroll { max_height = h, Column { width = px(content_w()), align = Stretch, parts.List { ... } } }
    -- as it should be
    Scroll { max_height = h, parts.List { ... } }     -- a vertical `Scroll` holds its content to its own width

## 390. `kachel/niri` has no action that takes a screenshot, so the shell runs the `niri msg action` command
Kind: missing · Weight: medium · Ticket: #392 · Issue: none

niri's screenshot actions (`screenshot`, `screenshot-window`, `screenshot-screen`) are in its IPC only as the command line
`niri msg action screenshot ...`. The guide of `kachel/niri` lists the actions that focus, start programs and change monitors,
and no screenshot. The shell therefore starts `niri msg action` with `std/proc.spawn`, and the answer is the command's status, not
niri's IPC answer. The command returns at once; the file comes later, and nothing in the guide says so.

    -- as it is: niri.screenshot is not offered; the shell spawns `niri msg action screenshot --path ...`
    -- as it should be: niri.screenshot(kind, path, callback), with the file written or the refusal of niri as the answer

## 391. The headless fake bus does not answer a shell's call to its own served name, so the shell's own notice is never shown or answered
Kind: tooling · Weight: high · Ticket: #392 · Issue: none

The shell serves `org.freedesktop.Notifications` and owns it. A `dbus.call` of its own `Notify` to that name is logged by the
fake (`DbusCall`) but is never answered, so the callback gets no id and the notice is never on a toast. Without the id, a press on the
notice (`ActionInvoked`) cannot be matched to it, and the actions (open, copy path, delete) cannot be tested headless. A fake file
that declares the name under `services` makes the name unowned instead (`ServiceUnknown` for niri's own notice), which breaks
the service as well. The tests check the request in the fake log, and the click and the toast are left to a real session.

    -- as it is: a headless run has no answer and no toast for a notice that the shell posts to itself
    -- as it should be: the fake bus routes a call to a served name of the same program, or the shell has a call that posts a notice

## 392. The folder of the pictures is in `user-dirs.dirs`, and Kachel can read neither that file nor an environment variable in a library
Kind: missing · Weight: low · Ticket: #392 · Issue: none

The folder of the pictures is the one of xdg-user-dirs: `XDG_PICTURES_DIR` is normally not an environment variable but a line of
`$XDG_CONFIG_HOME/user-dirs.dirs` (`fs.config_dir()`), such as `XDG_PICTURES_DIR="$HOME/Bilder"` on a German system. The shell reads the
file with `std/fs.read` at start and parses it in a pure rule (`dirs_value`, with its tests). The order is: the environment variable if
it is set, else the file, else `~/Pictures`. No module of the standard library gives an environment variable, so the variable is still
asked of `sh` once at start: `std/proc.spawn(["sh", "-c", "printf %s "$XDG_PICTURES_DIR""])`.

    -- as it is: the variable through sh, the file through fs.read, and the parsing in the shell
    -- as it should be: std/env.get("XDG_PICTURES_DIR"), and a std/fs or xdg helper that reads the user directories

## 393. There is no one-shot check that a file exists: `std/fs` has `read` (text only) and the `list` source
Kind: missing · Weight: medium · Ticket: #392 · Issue: none

A shot waits for its file. `fs.read` gives an error for a PNG (not UTF-8), so it cannot tell that a picture is there. The only
way found is `fs.list(dir)`, a source of the folder's entries: a derived value `arrived = listed(wait.name)` changes when the file comes,
and `shell.on_change` runs the notice. That works, but the source needs the folder to exist first (an error until then), and
the folder is made by a process (see 394).

    -- as it is: derived arrived = listed(name) over fs.list(folder)
    -- as it should be: fs.exists(path) as a source, or a read of a binary file (fs.read_bytes)

## 394. `std/fs` cannot remove a file, so a delete runs `rm`, and `std/fs` cannot make a folder either
Kind: missing · Weight: low · Ticket: #392 · Issue: none

A delete the user asked for removes the picture. `std/fs` writes and reads files and makes the folders of a write, but it has no
remove and no `mkdir`. The shell runs `rm -- PATH` and `mkdir -p DIR` with `std/proc.spawn`, and reads the status of each.

    -- as it is: proc.spawn(["rm", "--", path], ...) and proc.spawn(["mkdir", "-p", dir], ...)
    -- as it should be: fs.remove(path, callback) and fs.make_dir(path, callback)

## 395. The theme has no duration of a floating surface's exit, so the shot waits for a constant chosen by hand
Kind: missing · Weight: low · Ticket: #392 · Issue: none

The menu must have left the screen before niri is asked. Its exit is `theme.motions.float_out`, a `Motion` (`Ease(140ms)` at the full
look, 120 ms for `less`, none for `none`), and no function gives its duration. The shell waits `theme.float_leave` (200 ms, a constant
in `theme/`), which is over all three looks plus a frame.

    -- as it is: time.after(theme.float_leave, fn() shoot(...) end), with 200 ms chosen by hand
    -- as it should be: a "when this surface has left the screen" hook, or the duration of a Motion

## 396. On a fake clock `wait` does not run a timer that a call set, so a shot waits for `clock.advance`
Kind: docs · Weight: medium · Ticket: #392 · Issue: none

The inspector guide says that on a fake clock `wait` moves the clock itself. After `call target=screenshot name=region`, the shot
timer of 200 ms was not run by `wait`: the state showed no shot, and the shot came with `clock.advance by=300`. The timer was set inside
a call's handler. The guide does not say whether `wait` runs the timers of a call.

    -- as it is: `wait` answers once nothing moves; the 200 ms timer of a call is still pending
    -- as it should be: the guide says that `wait` runs the timers that a handler of a call set, or says that it does not

## 397. A child process cannot ask the shell with `kachel inspect` while the fake clock advances, so its answer is an error
Kind: tooling · Weight: medium · Ticket: #392 · Issue: none

A stand-in for niri ran `kachel inspect --socket S find id=...` to see whether the menu had left the screen. While `clock.advance`
ran, the request failed with `E0013 cannot talk to ... (os error 11)`, three times, and the check read the error text as an answer.
Run on an idle shell, the same command works. The order of the menu and the shot is therefore checked by the fake clock instead
(niri is not asked within 100 ms of the key).

    -- as it is: E0013 "Resource temporarily unavailable" for an inspector call from a child during clock.advance
    -- as it should be: the inspector answers a child's request while the clock advances, or says that it cannot answer

## 398. The notification guide does not say how a program posts its own notice, so the shell calls its own service over D-Bus
Kind: docs · Weight: medium · Ticket: #392 · Issue: none

The shell's notice of a screenshot (its preview, its actions, its click) must go through the notification service of the shell.
The guide of `kachel/notifications` has no function that posts a notice: "It draws nothing" and the service owns the name. The only
way found is `dbus.call` of `Notify` to `org.freedesktop.Notifications`, the name that the service owns, with the actions and the
`image-path` hint by hand, and the id of the answer to match `ActionInvoked` (see 391).

    -- as it is: dbus.call(notifications_service, "Notify", [...8 values...], fn(r) ... end)
    -- as it should be: notifications.post({app, title, text, picture, actions, time}, fn(id) ... end), with the actions of `invoke`

## 399. The notification guide does not name niri's own notice of a screenshot, so the shell drops it by its summary text
Kind: missing · Weight: low · Ticket: #392 · Issue: none

niri sends its own notice for each screenshot, with the summary "Screenshot captured" and no button. The shell shows it only for a
shot that it did not ask for, so the rule of the notifications drops a notice with this summary while a shot is expected (a deadline
of 60 s per shot, used up by the notice). Nothing in the guides says that niri sends it, or that a program may drop a notice of another
program by its text; the guide does not say which app name niri sends, so the shell cannot tell the notice by its sender.

    -- as it is: the summary "Screenshot captured", compared as a string, with deadlines kept in the screenshot package
    -- as it should be: a rule that sees the sender's application name, or a notifications guide that describes notices of compositors

## 400. A `let` in a component body is read once, so a value that changes does not reach the element
Kind: docs · Weight: high · Ticket: #393 · Issue: none

The load panel first had `let told_here = told_for(p.id)` in a row, and `let shown_temps = if more then ... end` in the sensor
list. A refusal that came in after the row was drawn never showed, and `f` never showed the warmest sensors beyond three. The
same was found for the media label (FINDINGS 38). The language guide says that a `let` is fixed by first use, but not that
this holds in a component body, so a reader does not know that a `let` there is a constant. A call in the place of the
property (`if told_for(p.id) then`, `for t in hottest(temps, if more then len(temps) else 3 end)`) works.

    -- as it is: a `let` in a component body keeps the value of its first build
    -- as it should be: the guide says that a `let` in a component body is read once, and that a changing value is a binding

## 401. The system fake's sensor `name` is the label, and I first took `part` for it
Kind: docs · Weight: low · Ticket: #393 · Issue: none

`kachel doc kachel/system` says that a temperature's `name` is the label (`Processor`, `Graphics`, `SSD`, or the sensor's own
label) and that `part` is the category (`processor`, `graphics`, `disk`, ...). The fake's error E0513 names the `part` values
but not `name`. My first fake had `"part": "Processor"` and `"name": "k10temp"`, and the panel showed `part`, so it showed
the category as the label; the fake's error then said that `part` is a category, which made the mistake clear. The error of
E0513 should say which field is a label.

    -- as it is: the error names the allowed values of `part`; the label is `name`, and only the type doc says so
    -- as it should be: the type doc and the fake's guide say that a panel shows `name`, and the fake's error says the same

## 402. A fake's `events` cannot replace the list of processes, so a process that ends before its answer cannot be tested
Kind: missing · Weight: medium · Ticket: #393 · Issue: none

`fakes/load-gone.json` was written with `events: [{after_ms, processes: [...]}]` to make firefox disappear while the list still
shows it (the list reads every 2 s). The fake refuses it: `unknown field processes, expected one of after_ms, cpu, memory,
graphics, temperatures, fans, traffic, disks` (E0513). So the answer `Gone` of `stop`/`force` cannot be driven headless. The
code path for it (the refusal is kept in words, `Err(problem)`) is in `load/state.kl` and is not covered by a test. The
system guide does not say whether a fake can remove a process while the shell runs.

    -- as it is: `events` replaces the processor, the memory and the sensor lists; not the processes
    -- as it should be: `events` may replace `processes` too, or the fake has a flag that ends a process between two readings

## 403. `texts_outside` in `tests/lib.sh` counts the texts of a `Scroll` that are clipped, against its own comment
Kind: bug · Weight: medium · Ticket: #393 · Issue: none

The helper's comment says "Nothing is counted in a list that scrolls", but the code skips only the titles (`panel-title-`).
A list of 300 process rows in a `Scroll` gave 876 texts outside the frame, because the rows that the scroll does not show are
in the tree with bounds outside the frame. The load tests count the texts of the panel except the rows of the list
(`tests/load-many.sh`, `outside_but_rows`), which is a copy of the helper, and do not change the shared helper.

    -- as it is: `texts_outside` counts every text with bounds outside the frame, clipped rows of a `Scroll` included
    -- as it should be: a text inside a `Scroll` counts only inside the visible part of the scroll, as the comment says

Corrected when the ticket was merged: a text that a `Scroll` inside the panel has moved out of its view is not counted.

## 404. The content of a panel has its natural height, so a list that takes the height that is left makes the panel scroll
Kind: awkward · Weight: high · Ticket: #393 · Issue: none

The stage puts the body of a panel into a `Scroll` of the panel's inner height (`panel-body`), and gives the body itself no
height. A `Scroll { grow = 1, shrink = 1, min_height = 0px }` inside the body therefore takes its natural height, which is the
whole list, and the body is taller than the frame. A row that the list brings into view (`in_view`) then scrolls the panel's
own `panel-body` and moves the graphs out of the frame: the first screenshot of 300 processes showed the list at the top of
the frame and the graphs gone. The fix is a body root that has the inner height of the frame (`height = px(inner_h)`), so that
the list gets what is left. The styles guide and the rule "grow, shrink and min_height down to the Scroll" do not say that
the root of a panel must have a height.

    -- as it is: a body with `grow = 1, shrink = 1, min_height = 0px` in a panel is as high as its content
    -- as it should be: the guide says that the body of a panel is given the inner height of its frame, or that its root needs `height`

## 405. `find` and its JSON give no `computed.ellipsis`, so a cut text cannot be found by the inspector
Kind: missing · Weight: low · Ticket: #393 · Issue: none

The styles guide says that `computed.ellipsis` is true on a text whose line is cut to its box. `kachel inspect --json find`
gives the node with its `props` and no `computed`; the check of a cut name needed the whole tree (`node_chunk` in
`tests/lib.sh`).

    -- as it is: `find` gives `type`, `id`, `text` and the path
    -- as it should be: `find --json` gives `computed` as `tree` does, or `find` takes `ellipsis=true`

## 406. A panel has no handler for its closing, so the host has to watch it to start and stop a reading
Kind: missing · Weight: medium · Ticket: #393 · Issue: none

The entry of a panel has `on_open` and no `on_close`. The load panel reads its graphs only while it is open, so `main.kl`
has `shell.on_change(fn() panels.is_showing("load") end, fn(b) load.watch(b) end)`, which the panel table could carry itself.
The same applies to the media and the sound panels, which do their own cleanup when they close.

    -- as it is: `on_open` is the only hook of an entry; closing is seen by a `shell.on_change` in `main`
    -- as it should be: an entry with `on_close`, or a guide line that says how a panel learns that it is shut

## 407. A filled graph of a history needs one element per sample: a shader takes scalar parameters only
Kind: missing · Weight: low · Ticket: #393 · Issue: none

The graphs of the load panel are 60 boxes each, one per sample, filled from the bottom (six graphs with 60 columns come to
about 360 boxes). A shader would draw a line in one element, but the shader parameters are `float`, `Length`, `Color`, `int`
and `bool` (the styles guide), so a history of 60 values cannot be passed to it. A `Path` or a list-valued parameter would
draw a line of one element.

    -- as it is: a history is drawn with one Box per sample
    -- as it should be: a paint that draws a line through a list of values, or a shader parameter that is an array of floats

## 408. `shell.on_change` is the only place where a history can be recorded, so the readings of a panel are wired in `main.kl`
Kind: awkward · Weight: low · Ticket: #393 · Issue: none

A component cannot accumulate a sample, and a package cannot read a source by itself while its panel is shut except through
a binding that `main` hands to `shell.on_change`. The load package has `sample()` (None while shut) and `record()`, and
`main.kl` wires them in two lines. It works; it spreads the panel over two files, which the styles and the surfaces guides
do not describe.

    -- as it is: `shell.on_change(read, f)` in `main`, with `read` gated by a state of the package
    -- as it should be: the surfaces or services guide has a line on recording a source over time in a package

## 380. `kachel/niri` has no action to close a window or to move it to another workspace; niri's index is per monitor of the window
Kind: missing · Weight: medium · Ticket: #391 · Issue: none

The overview closes a window with `x` and moves one with Shift Up and Down, and a drag of a tile onto another line moves it there. The
module has `focus_window`, `focus_workspace` and `spawn`, but no close and no move. The overview runs `niri msg action` through
`std/proc`, as the session menu runs `niri msg action quit` through `niri.spawn`: `close-window --id N`, and `move-window-to-workspace
--window-id N --focus false REF`.

The reference follows niri 26.04: an index counts on the monitor that the WINDOW is on, while a name is found on every monitor. So a
numbered workspace of another monitor is reached in two steps: `move-window-to-monitor --id N OUTPUT`, and, when that has ended with status
0, `move-window-to-workspace` with the index. A named workspace is its name on any monitor. The choice is the pure rule `move_plan` in
`overview/rules.kl`; a refusal of niri is shown in the overview (`could not move the window: ...`, `could not close the window: ...`), and
the second step does not run after a refusal. The tests put a fake `niri` on the PATH (`fakes/bin/niri`), so no test reaches a real niri.

    -- as it is: niri.spawn(["niri", "msg", "action", "move-window-to-workspace", "--window-id", "10", "--focus", "false", "2"]) (no status, no refusal)
    -- as it should be: niri.close_window(10, callback) and niri.move_window(10, WorkspaceRef, callback) with the monitor of the window, and the
       index of another monitor reached through its window's monitor

## 381. `kachel/niri` does not give a window's place in the scrolling layout, so windows of a workspace come in id order
Kind: missing · Weight: medium · Ticket: #391 · Issue: none

The overview should show a workspace's windows in niri's order of columns. `niri.Window` has no `layout` (niri's IPC has
`pos_in_scrolling_layout`), so the tiles of a line follow the order of the ids, which is the order in which they were opened.

    -- as it is: type Window = {id, title, app_id, pid, workspace_id, is_focused, is_floating, is_urgent}
    -- as it should be: the same record with `column` and `tile` (niri's pos_in_scrolling_layout), or a sorted list of the windows

## 382. A key reaches a surface's `on_key` only from a focused element: the handler of the body did not get the keys
Kind: docs · Weight: medium · Ticket: #391 · Issue: none

I put `on_key` on the root `Box` of the body of a floating surface, and with nothing focused no key reached it: the inspector's `key`
answered with the surface's root and nothing took it. The keys reached the `on_key` of the `Floating` itself (its `on_key` prop, "the keys
of the surface that nothing in the content takes"). The surfaces guide says that a key with nothing focused starts at the surface's root,
but not that the root is the only element that gets it, nor that a `Box` with `on_key` is not on that path.

    -- as it is: the keys of a floating surface with no focus go to the surface's root, which is the frame, not the content
    -- as it should be: the guide says that `on_key` of the surface (Floating) is the one that gets the keys while nothing has the focus

## 383. A fake niri keeps what an action changed for the rest of the run, so a run that reads the focus must start its own
Kind: docs · Weight: low · Ticket: #391 · Issue: none

`FocusWindow` in the fake changes the focused window for the rest of the run: a test that focuses window 10 and then opens the
overview again finds window 10 focused. The fakes guide says that actions are recorded (`--fake-log`), but not that they are applied.

    -- as it is: the fake applies the focus, and the next open of a surface starts from it
    -- as it should be: the fakes guide says so, or there is a way to reset the fake

## 384. On a fake clock, `settle` moves the clock to the next due event, so events that are due soon come in before the first key
Kind: awkward · Weight: low · Ticket: #391 · Issue: none

A fake of niri with `events` at 400 ms and 800 ms had both of them applied by the first `settle` after the call that opened the
overview. To test a cursor that sits on a window before a change I had to put the events at 3 s and 3.5 s and advance the clock by hand.

    -- as it is: settle runs the clock on to the next event and beyond when nothing else is due
    -- as it should be: a helper that waits for the frames without moving the clock (or the guide says that settle moves the clock)

## 385. A cursor that glides over a wrapped grid of tiles cannot be driven: the laid-out place of a node is not known to the program
Kind: missing · Weight: low · Ticket: #391 · Issue: none

The rules ask for one cursor pill that glides to the chosen row. A `List` does this with a `translate_y` from the row index. The overview
has tiles in rows that wrap, so the place of a cursor depends on the width of the line, and the program cannot read it. The cursor is a
ring that fades instead of a pill that glides.

    -- as it is: a ring on the tile (`paint` with a `Border`), which changes at once
    -- as it should be: a way to read the box of a node (or a `Row` of a fixed wrap count), to drive a `translate` of the cursor with `~ theme.motions.cursor`

## 386. A `Border` on a box that holds a wrapped row draws its edges through the tiles when the box is lit
Kind: bug · Weight: low · Ticket: #391 · Issue: none

A line of the overview that is the drop target had `paint = [Fill(raised), Border(focus_line, accent)]`. The picture of a drag showed
small pieces of the border at every tile's edge, at the top and the bottom of the line, outside the lit box. Changing the paint to a
fill of the line colour removed them. I did not find out why.

    -- as it is: a Border on a Box whose children wrap draws pieces of its edge outside the box
    -- as it should be: the Border is drawn only on the edge of the box (see the picture in .agent-notes/m18/pictures/391/drag.png of the first try)

## 387. A launcher takes its table of commands once, when it is offered, so a command that depends on niri cannot leave itself out
Kind: missing · Weight: low · Ticket: #391 · Issue: none

`launcher.offer(cs)` sets the table one time, at the start of the shell, and niri has not reported its workspaces by then. So the entry
`overview` is in the table also without niri; it does nothing there (the call opens nothing, because `overview` is not offered without
niri).

    -- as it is: offer(cs) assigns the table once; a derived table read at the start sees no workspace
    -- as it should be: the table follows the values it reads, or a command has a condition of its own that the launcher checks

## 388. A Text in a column is not cut by the width of its column: a title too long for its tile ran over the tile's edge
Kind: awkward · Weight: medium · Ticket: #391 · Issue: none

The titles of the tiles were in a `Column` whose width was set; the `Text` in it kept its natural width, so it ran past the tile. Only a
`Text` with a `width` of its own, or one in a `Row` that has a width, is cut with an ellipsis. The guides of `styles` and `widgets` do not
say which of the two cuts a text.

    -- as it is: Column { width = px(w), Text { text = long, min_width = 0px, shrink = 1 } }: the text is not cut
    -- as it should be: the guide says that a text is cut by its own width (or by the row it is in), and that a column gives its children its width

## 410. `audio.spectrum` gives levels while PipeWire is away, against the guide
Kind: bug · Weight: medium · Ticket: #395 · Issue: none

The guide of `audio` says: "While nothing is known, or PipeWire is away, every value is 0.0." A fake with a tone at 1 kHz
and `{"after_ms": 0, "connected": false}` still answers the tone: band 16 of 32 is 30 px tall. Either the fake does not
take `connected` for the spectrum, or the service keeps the last levels. `tests/visualizer-panel.sh` has this check; it
fails until the answer is settled.

    -- as it is: connected false, the tone still gives levels (band 16 of 32 at 30 px)
    -- as it should be: connected false, every band is 0.0, as the guide says

Fixed in Kachel: the fake answers 0.0 while PipeWire is away; the packaged binary follows when the coordinator merges.

## 411. A pair from `array.enumerate` is read by destructuring, and `p.0` is a parse error
Kind: docs · Weight: low · Ticket: #395 · Issue: none

`array.map(array.enumerate(levels), fn(p) {i = p.0, level = p.1} end)` is E0101 "expected identifier, found integer `0`".
The guide lists `enumerate` as "pairs of each element with its index" but does not say how a pair is read. `let (i, level) = p`
in a named function works.

    -- as it is: expected identifier, found integer `0`
    -- as it should be: the guide shows how a tuple is read (`let (i, v) = p`, or `p.0` if that is the form)

## 412. A sub-folder of a package is checked on its own, and every sibling import is unknown
Kind: awkward · Weight: low · Ticket: #395 · Issue: none

`kachel test arrange` and `kachel check visualizer` report E0207 "unknown package `theme`" and "`sound`" for every sibling
import of the folder, and `kachel check visualizer` ran for more than 120 s before it ended with no output. The check of the
whole package (`kachel check .`) is the one that means something.

    -- as it is: E0207 for every import of a sibling, and a long wait
    -- as it should be: a folder that is not the root is named as such ("check the package at the root"), or it resolves its siblings

## 413. A program's folder must link every package it imports, and `kachel check .` at the root does not see the lock
Kind: missing · Weight: medium · Ticket: #395 · Issue: none

`lock/` is a program of its own: it holds symlinks to the packages it uses. `arrange/modules.kl` now imports `visualizer`, and
`lock/` had no `visualizer` link, so the lock screen did not start (E0207, `lock-caps`, `lock-screen`, `lock-password`,
`stage-passwords`, and the Home Manager test). `kachel check .` at the root passed. I added `lock/visualizer -> ../visualizer`
by hand.

    -- as it is: `kachel check .` is silent; the lock fails when it starts
    -- as it should be: the check of `.` also checks each program's folder (`lock/`) and names a missing link

## 414. `measure.sh` cannot measure a panel or a module of the bar with a fake of its own
Kind: missing · Weight: medium · Ticket: #395 · Issue: none

`measure.sh` starts its shell with fixed fakes (`sound-one.json`, `network.json`) and toggles the calendar. The media panel and
the visualizer module of the bar need a playing player and a spectrum, so their cost cannot be measured with it. I measured
with a script of my own in a scratch folder, with the same means (`/proc` CPU, the fake clock stepped by `clock.advance`).

    -- as it is: the script has one set of fakes and one panel
    -- as it should be: the fakes and the panel to toggle are given by arguments (`MEASURE_FAKES`, `MEASURE_PANEL`)

## 415. A panel's height is a fixed length, so a part that adds lines to it changes the entry
Kind: awkward · Weight: low · Ticket: #395 · Issue: none

`panels/media.kl` gives the media panel `height = theme.sizes.media_panel_h`. The spectrum adds 40 px to the content, so the
entry now says `if visualizer.visible then ... else ... end`. A panel that follows its content has no way to say so.

    -- as it is: a fixed length in the entry, and an `if` in each panel that grows
    -- as it should be: the entry takes the height of its content (or a height that is added to it)

## 416. A `set` event of the media fake does not change the player's status in the shell
Kind: bug · Weight: medium · Ticket: #395 · Issue: #426

`fakes/media-pause-run.json` has `{"after_ms": 1000, "set": {"service": "org.mpris.MediaPlayer2.spotify", "path": "/org/mpris/MediaPlayer2",
"interface": "org.mpris.MediaPlayer2.Player", "name": "PlaybackStatus", "value": {"Str": "Paused"}}}`. The dbus guide says the set changes
the property and announces it. In the run the media label still shows the play sign (`▶`) 1.5 s after the set, so the shell never sees the
pause. `tests/visualizer-run.sh` cannot test a pause during the run until this works.

    -- as it is: PlaybackStatus set to Paused at 1 s; the label still shows `▶` at 1.5 s
    -- as it should be: the label shows the pause sign at once, and the visualizer sinks

Being fixed in Kachel (#426). Until the new binary, the pause test adds a `PropertiesChanged` signal of the service at the same
`after_ms`; with it the shell sees the pause.

## 417. A plain `let` in a component body is read once, so the spectrum stayed at its first value
Kind: docs · Weight: low · Ticket: #395 · Issue: none

`let levels = if reads then audio.spectrum(bands, 30) else ... end` in a component body gave the first levels for the whole run, and
the bars never moved; the frame count stayed at 2. The guide (`surfaces`, "Still made once") says a plain `let` of a prop or of state
is read when the component is made, and that a `derived` value follows what it reads. The compiler gives no hint. Declared as
`derived levels = ...`, the bars follow the tones, and a pause arrives.

    -- as it is
    let levels = if reads then audio.spectrum(bands, 30) else array.repeat(0.0, bands) end
    -- as it should be
    derived levels = if reads then audio.spectrum(bands, 30) else array.repeat(0.0, bands) end

## 360. `kachel fmt --check` without a path stops at once with E0024, and the message does not say a path is needed
Kind: tooling · Weight: low · Ticket: #422 · Issue: none

The usage line shows `<PATH>` in the help, but the error names no argument and no example. Passing `.` works.

    -- as it is
    E0024: missing argument
    -- as it should be
    E0024 names `<PATH>` and shows `kachel fmt --check .`.

## 361. A type annotation on a component prop is a parse error at the colon, and the error does not say that props take none
Kind: awkward · Weight: medium · Ticket: #422 · Issue: none

`Dropdown({id: string, entries: [Entry]})` gives E0101 "expected }, found :". The props are untyped and their types come from the use in the body, but the error does not say so, so the annotation is read as a syntax mistake.

    -- as it is
    E0101: expected }, found :
    -- as it should be
    The error says that a component's props take no type, and names the form without the annotation.

## 362. An open `Popup` gets a new surface id when its content changes size, so a held `popup-N` stops being found
Kind: awkward · Weight: medium · Ticket: #422 · Issue: none

Typing into the filter of a dropdown made the list's surface `popup-2` while the test held `popup-1`: the next key and `find` reported "no open surface popup-1". The surfaces guide says each popup is named `popup-N`, counted from 1 per run, and does not say that a change of size gives it a new name.

    -- as it is
    E0025: no open surface `popup-1`
    -- as it should be
    The guide says a popup keeps its surface while it is open, or says that a resize replaces the surface and how a test finds the new one.

## 363. The inspector's `key` takes a name as a string, and a digit is read as a number
Kind: tooling · Weight: low · Ticket: #422 · Issue: none

`insp key key=8` fails with "`key` must be a string". The keysym names for digits are not in the inspector's text, and `insp type` on a popup closed the popup in the run that was checked.

    -- as it is
    E0025: `key` must be a string
    -- as it should be
    The inspector's text says how to send a digit (a quoted name or `type`), and `type` keeps a popup open.

## 364. Bounds come back as floats such as `708.0`, so shell arithmetic on them fails and the click goes to nowhere
Kind: docs · Weight: low · Ticket: #422 · Issue: none

`bounds_of` prints `x y w h` as floats. `$((x + 7))` stops with "x must be a number" and the command runs with an empty coordinate, which the inspector then passes on as no click. The test passed for the wrong reason until the value was printed.

    -- as it is
    E0025: `x` must be a number
    -- as it should be
    The inspector's `pointer` and `click` take floats, or the guide says the bounds are floats and gives an awk example.

## 365. A press on a slider track without a move is a pick, and a level changes only when the pointer moves
Kind: awkward · Weight: medium · Ticket: #422 · Issue: none

`Slider` sets its value in `on_drag`, and a plain `click` is the `on_pick` of the track. A level that wants a click to set it cannot read the place of the press: `on_pick()` has no position. The test needed a down, a move of 8 px and an up to set the value.

    -- as it is
    a click on the track of `Slider` does nothing; a press with a move sets it
    -- as it should be
    `on_pick` gets the position of the press, or the guide says a click does not set a slider and shows the drag.

## 366. A row inside a `Box` in a stretched column kept its content width: the writer missed that a Box aligns its child at `Start`
Kind: docs · Weight: low · Ticket: #422 · Issue: none

`Column { align = Stretch, Box { in_view = ..., Row {...} } }` left the rows at their content width, so the right edges differed by up to 50 px. The styles guide says a `Column` and a `Box` start their children with `Start` by default (its axis section), which I read as a column rule and not as a rule for a box inside a column. `Column { in_view = ..., align = Stretch, row }` fixed it.

    -- as it is
    rows of different width in a stretched column
    -- as it should be
    The writer reads the axis default of a Box; this is a finding about my reading, not a gap in Kachel.

## 367. `state.get path=PACKAGE` prints the first state as text and the whole package only as JSON
Kind: docs · Weight: low · Ticket: #422 · Issue: none

The text form answers `state module_palette = ""`, which looks like one state was asked for. Only `--json` lists every state of the package, as I found when the test failed.

    -- as it is
    state module_palette = ""
    -- as it should be
    The text form lists the states of the package, or the inspector text says that `--json` gives all of them.

## 368. A `below` closure that reads a state is not drawn again when the state changes
Kind: bug · Weight: medium · Ticket: #422 · Issue: none

`below = fn() if open then Keys {} else Column {} end end` did not show the keys after their row opened, while a component that reads the same state (`component KeysRow()`) did. I did not find in the guides what a closure in a page field is re-read on, so the finding is the observed behaviour.

    -- as it is
    the keys stay hidden after their row opens
    -- as it should be
    A closure that reads a state is drawn again when the state changes, or the guide says it is not.

## 369. A name in one package that another package also uses gave E0204 (cyclic initialisation) at the use, not at the two declarations
Kind: awkward · Weight: medium · Ticket: #422 · Issue: none

`rows` in `settings.kl` and `rows` in `sound.kl` (a package that imports settings) gave E0204 "cyclic initialisation of `rows`" at the use of the name, not at the two declarations. The rename to `page_rows` removed it. The error does not say that the two names are different declarations that collide.

    -- as it is
    E0204: cyclic initialisation of `rows`
    -- as it should be
    E0204 names both declarations and the import that makes the cycle.

## 520. A test that reads `bounds` of a row in a `Scroll` is misled: the row is scrolled on the screen, `bounds` is the place in the layout
Kind: awkward · Weight: high · Ticket: #422 · Issue: none

A Window of 300 by 200 px holds a `Scroll { max_height = 120px }` with 20 rows, each `Text { in_view = cur == n }`; Down moves `cur` by one. The `in_view` scroll works: after nine keys the Scroll offset is 175 and row 9 is painted at y 91 while its `bounds` say y 266. The settings window at 640 by 400 scrolls the same way. My test read `bounds` and reported rows 7 to 10 as out of view, which was wrong. The test now reads `painted` (fallback `bounds` when a node has none). The mini program is kept at `/tmp/claude-1000/s/514076376713/scratchpad/m18/mini-inview/main.kl`. The docs should say that `bounds` is the layout place and `painted` the place on the screen, and that a test of a scrolled element reads `painted`.

    -- as it is
    a test reads `bounds` of a row in a Scroll and reports it out of view, though it is painted in view
    -- as it should be
    the docs say: a scrolled element is checked by `painted`; `bounds` is the place before the scroll.

## 521. A `Text` in a stretched `Column` keeps its natural width, so it cannot be cut to the column's width
Kind: awkward · Weight: medium · Ticket: #422 · Issue: none

A program name in a `Column { align = Stretch }` stayed 457 px wide in a page of 382 px: `shrink = 1` and `min_width = 0px` act along the main axis only, and Stretch does not narrow. The name shows an ellipsis only inside a `Row` that is itself stretched (`Row { Text { grow = 1, shrink = 1, min_width = 0px } }`). The guide's text section does not say this.

    -- as it is
    the name overflows the page; only a Row around it makes the ellipsis work
    -- as it should be
    the guide says a Text in a Column is cut to the column's width, or says it is not.

## 522. `record` spreads its frames evenly over the motion, so a film strip cannot show chosen times
Kind: awkward · Weight: low · Ticket: #422 · Issue: none

The opening of the preset list runs 400 ms; `record do=key ... frames=5` answered the times 0, 96, 208, 304 and 400 ms, and `--json` without `frames` answered 0, 32, 80, 112, 144, 176, 224, ... 400. The request was 0, 40, 80, 140 and 220 ms. Stepping the fake clock with `clock.advance by=40` after a key answered `{"advanced":0}` and the screenshot of the popup failed. The picture is `pictures/422/film-preset-open.png`.

    -- as it is
    the frames are at the times the motion gives; no way to ask for a time, and `clock.advance` does not step a motion that a key started
    -- as it should be
    a `record` with `at=[0, 40, 80, 140, 220]`, or `clock.advance` steps a running motion.

## 523. A size that a page and a panel both use cannot be changed for the page alone
Kind: awkward · Weight: low · Ticket: #422 · Issue: none

`theme.sizes.slider_width` is the default width of the control center, media and sound panel sliders as well as of the settings sliders. The settings window needs 180 px to fit at 640 by 400 while the panels keep 220 px, so the settings use a new size `settings_slider_w` in the same record. Nothing in the theme tells which size belongs to which surface.

    -- as it is
    a change to the settings size moves the panels too, unless a new size is added
    -- as it should be
    a theme size that is set per surface, or a note in the theme of what uses a size.

## 524. The settings page at 640 by 400 has no horizontal scroll, so a row wider than the page is cut without a sign
Kind: bug · Weight: medium · Ticket: #422 · Issue: none

A saved network row needs a name, a 100 px state box and a 280 px actions box; at 640 by 400 the page is 368 px wide, so the "forget" button ran past the page edge. No test reported it: a button is not text, and the text check looks for ellipses only. The row now puts its actions on a second line. The same goes for a Text with a long name that a Column does not cut (see 521).

    -- as it is
    a row wider than the page is clipped with no ellipsis and no sign; settings-text passes
    -- as it should be
    the fit check reports a control that the page clips, not only text.

## 525. An element in a match arm is rebuilt on each change of the value, so a drag stops after one move and a switch does not glide
Kind: bug · Weight: high · Ticket: #422 · Issue: #427

`match c` in `ControlView` matched the whole control, so a level's value changed the arm's payload and Kachel built the slider anew at each change. The new element had no drag in progress, so a drag moved the level once (668 down, then 676 gave 14 px, and 690, 720 and 650 gave nothing), and a motion started at its end, so switches and sliders did not glide. The same holds for any match arm that holds an element with a drag, a motion, a state, a popup or a field whose value changes while it is shown: the media seek, the sound output and the OSD card had it too. The fix matches on a payload-free kind (`kind_of`) and reads the payload through accessors, or uses an `if` with `is_some`. The test is `tests/drag-follow.sh`, and the settings test `tests/settings-mouse.sh` passes at 180 px.

    -- as it is
    a drag moves a slider once; the element of a match arm is new at each change of the scrutinee's value
    -- as it should be
    an element in a match arm stays while its arm stays chosen; only its props follow the value, as the guide says for a drag.

## 371. A page cannot read the width of its window, so a row cannot choose what to show on a narrow window
Kind: awkward · Weight: low · Ticket: #423 · Issue: none

The output of a program should show its name where the page is wide and only a small arrow where it is narrow. A page has no way to ask for its width, so the row shows the arrow at every width.

    -- as it is
    a page cannot read its width; a row cannot leave a control out on a narrow window
    -- as it should be
    the guide says whether a page can read the width it gets (a prop or a callback on resize); until then a row is the same at every width

## 372. A click on a control inside a row does not reach the row, so a switch needs a click of its own
Kind: awkward · Weight: medium · Ticket: #423 · Issue: none

The switch is a `Box` with no `on_click`, placed in a row whose `on_click` runs `press_row`. A click on the switch did nothing, so the mute of a program did not change. A click on the row (its label) does reach the row. The guide does not say whether a click on a child without a handler passes to the parent. The fix is an `on_click` on the switch itself (`SwitchView`), which is a change in `settings/controls.kl`.

    -- as it is
    a click on a switch in a row does nothing; only a click on the row's label or its empty parts turns it
    -- as it should be
    the guide says that a click on a child without a handler goes to the parent, or it says it does not

## 373. A choice shows its value at full length, so a long value runs past its box
Kind: bug · Weight: medium · Ticket: #423 · Issue: none

A `Dropdown`'s trigger (`ValueView` in `settings/controls.kl`) had a `Text` with no `max_width`. A profile with a long title ("Analog Surround 8 Output") made the trigger wider than the page: its right edge was at 820 px in a page of 720 px. The trigger text now has `max_width = settings_note` (100 px) and is cut with an ellipsis. The guide does not say that a `Text` in a `Row` that is not stretched keeps its natural width.

    -- as it is
    a long value of a choice runs past the choice's box and the page
    -- as it should be
    the guide says a text in a row keeps its natural width unless it has a `max_width`, and `Dropdown` takes a max width for its value

## 374. A record type has no default fields, so a new field for all settings would touch every page
Kind: awkward · Weight: medium · Ticket: #423 · Issue: none

The order proposed a `keys` field on `Setting` with an empty default. The language has no default for record fields, so a new field means a literal change in every page (about thirty `Setting` literals). The letters of a row are a control instead (`Letters({keys})` in `settings/controls.kl`), which is drawn as nothing; the window reads them from the row's controls. Other pages stay as they are.

    -- as it is
    a new field of a record type is a change of every literal that builds the type
    -- as it should be
    the guide says whether a record field can be optional (or has a default), and what to do when it cannot

## 376. A search result in a closed row finds the row, but does not open it
Kind: awkward · Weight: medium · Ticket: #423 · Issue: none

The search of the settings finds a setting by its words, and Enter goes to its page with the row in focus. The balance of the sound page is in the devices row, which is closed (its rows are in the page only while it is open), so the search finds the row "devices" and not the balance. The order said that a result in a closed section opens it; that is not done. `tests/sound-page-search.sh` checks what happens now: the row is found and Enter on it opens it.

    -- as it is
    a search for a setting in a closed row finds the row, and the setting is not on the page until the row is opened
    -- as it should be
    a result in a closed row opens it, so the setting is shown at once

## 460. `std/str` has no bytes and no percent-encoding, so a place name with a letter outside ASCII cannot be put into an address
Kind: missing · Weight: medium · Ticket: #388 · Issue: #428 (fixed)

Fixed: Kachel sends a space and a letter outside ASCII in the path and the query with their percent codes (`München` as
`M%C3%BCnchen`, `kachel doc guide http`). `place/rules.kl` no longer replaces the space and keeps only the signs that a query reads
(`%`, `&`, `+`, `#`, `?`, `=`, `/`) as codes; tests/place-search.sh types `München`, `Ørsta` and a name with a space, and chooses them.
The text below is the state before the fix.

The geocoding search puts the typed name into the query of `https://geocoding-api.open-meteo.com/v1/search?name=...`. The guide of
`std/http` says an address must be valid, and `std/str` has `chars`, `replace` and `slice`, but no way to get the UTF-8 bytes of a
character and no `ord`, so a name such as `Tromsø` cannot be percent-encoded. `place/rules.kl` encodes the few ASCII signs that an
address must not hold (space, `&`, `+`, `#`, `%`, `?`, `=`, `/`) by replacing them, and sends the other letters as they are; the
request is then refused as invalid. Found while writing `place/rules.kl` from `kachel doc std/str` and `kachel doc guide http`.

    -- as it is
    no way to write "ø" as %C3%B8 in Kachel (no bytes, no char code)
    -- as it should be
    `std/str` gives the UTF-8 bytes of a string, or `std/url` gives `encode(text)`, or the guide of `http` says that the query is the
    caller's own job and how to do it.

## 461. A `test` cannot make a `Time`, so the rules of sunrise and sunset can only be checked on a fake clock
Kind: missing · Weight: medium · Ticket: #388 · Issue: none

A pure `test` has no clock and no constructor for `Time` (`std/time` has `now`, `current`, `format`, `between` and `plus`, but no
way to make a time from a date or from an epoch number), so `nightlight.sun(at, lat, lon)` cannot be called with a known day in a
`test`. The solstices at Hannover, the equator and Tromsø are therefore checked in `tests/daynight-sun.sh` on `--fake time`, with the
values checked by a NOAA oracle outside Kachel (Hannover, 2027-06-21: rise 04:58, set 21:46 CEST; the oracle gives 02:58 and 19:47 UTC).

    -- as it is
    `test "..."` cannot name a day: the rules that depend on a time are tested only in a headless run
    -- as it should be
    `time.at(...)` or a `Time` literal, usable in a `test`, or `time.format(t, ...)` the other way round, so that a test is a pure check.

## 462. A `Time` cannot be kept in a settings file: it has no serde, and the only number of it is the text of `%s`
Kind: awkward · Weight: medium · Ticket: #388 · Issue: none

A hold of the night light ends at the next change of its plan, and the shell must know after a restart which change that was. The
record of a setting (`kachel/settings`) takes `serde` values (numbers, strings, records, enums), and `Time` is not one of them, nor is
there a way from a number back to a `Time`. The package keeps the change as the epoch seconds that `time.format(t, "%s")` prints, and
reads them with `str.parse_int`; the comparison with the time now is made the same way. It works, but it is a workaround.

    -- as it is
    `time.format(t, "%s")` and `str.parse_int` give the seconds; nothing goes back
    -- as it should be
    `Time` is `serde` (as epoch milliseconds), or `time.seconds(t): int` and `time.from_seconds(n): Time` exist, and the guide of `std/time` says how to keep a time.

## 463. The variants of two enums of one package clash, and another package reaches a variant as `package.Variant`
Kind: awkward · Weight: low · Ticket: #388 · Issue: none

`daynight/rules.kl` has `enum Choice {Off, On, Sun, Times}` and `enum Shade {ByHand, Sun, Times}`. Inside the package `Sun` gave E0213
("ambiguous variant") and the fix text says to write `Choice.Sun`; from the settings package `daynight.Choice.Sun` gave E0210 ("package
`daynight` has no item `Choice`"), and `daynight.Sun` is the way that works. The variant of another package is found only as the
package's own name, so two enums with one name in one package cannot both be used from outside. Renamed to `WithSun` and `WithTimes`.

    -- as it is
    E0213 at `Sun`, then E0210 at `daynight.Choice.Sun`
    -- as it should be
    E0210 says that the variant is reached as `daynight.Sun`, or the qualified form `daynight.Choice.Sun` works from outside.

## 464. A field that exists does not take the keys when its `autofocus` turns on, and Tab does not reach a field under the rows of a page
Kind: bug · Weight: medium · Ticket: #388 · Issue: none

The field of the place is below the rows of its page. `parts.Field {autofocus = editing}` with `editing` set by the row's press did
not take the keys: its `autofocus` is read when the field is made, and the field was made once, when the page opened. Tab did not reach
it either (eight presses). Making the field again with `match editing` (`true => PlaceField {auto = true}`, `false => ...`) gave the
keys to it, so the keyboard path works now; that is a trick. The guides that `kachel doc guides` lists do not say that `autofocus` is
read only at creation (there is no guide of `parts`). Round 2: `autofocus` is read only at the creation of a field, nothing else:
turning it on later does nothing, so a field that must take the keys is made again (a `match` on the state). The row of the place
now makes its field that way (`settings/field.kl`).

    -- as it is
    the field keeps the keys only after a click, or after it is made again by a `match`
    -- as it should be
    `autofocus` takes the keys when it turns true, or the guide says that it is read at creation and how to make the field again.

## 465. A hold of the night light does not survive a restart: the service starts without it, and a sleep is seen only by a check
Kind: missing · Weight: high · Ticket: #388 · Issue: none

The user's hand switch of the night light holds until the next change of the plan (`nightlight.until()` says when), but the service
keeps that only while the shell runs. After a restart the plan would warm the light again, and the user's switch is gone. The package
keeps the hold in its own file (the epoch seconds of the change it was made for) and applies it again at the start, when the change is
still the last one; a change that has come since drops it. What is missing is a wake: a monotonic timer does not run while the machine
sleeps, so a sleep across a change is seen only by a check at least once a minute. The schedule of light and dark checks each minute
(`time.after(min(60s, until next change))`), as the night light service does inside.

    -- as it is
    `nightlight.follow` after a restart does not know a hold; a sleep over a change is seen by the service's own minute check only
    -- as it should be
    a hold of the service survives a restart (kept by the service), or `kachel/power` or `time` gives a signal after a resume that
    a program can wait for, and the guide of `nightlight` says which check is made, and how often.

## 466. A fake's log has the calls of some services in the file of `--fake-log` only, and `fake.log` answers E0010 for others
Kind: docs · Weight: low · Ticket: #388 · Issue: none

The guide of the tests says `--fake-log` writes the calls of the fakes. Its error says it needs a fake of `niri`, `fs`, `dbus`,
`audio`, `brightness`, `clipboard`, `http` or `system`, and the night light (`nightlight`) is not in that list, so its calls are only in
`kachel inspect fake.log service=nightlight`. `fake.log service=http` answered E0010 "there is no fake for the service `http`" while the
http fake answered the requests, and only the file of `--fake-log` had them (`GET https://host/path?... headers:`, the query elided).

    -- as it is
    E0010 for `fake.log service=http`; the nightlight calls are not in the file
    -- as it should be
    the guide of `http` and `nightlight` say where the calls of their fake are read (the file or `fake.log`), and `fake.log` gives the http calls too.

## 467. A fake night light logs a `set` with `over_ms` 0 when the plan starts, so a log cannot tell a hand switch from the plan
Kind: docs · Weight: low · Ticket: #388 · Issue: none

`nightlight.follow(...)` at the start logs `{"Nightlight":{"set":4000,"over_ms":0}}` (the plan's warmth, at once), which a
program did not ask for; the guide says only that `set` is logged. The tests count the `set` lines before and after a change, which
works, but the guide should say what a follow logs.

    -- as it is
    a `set` line with `over_ms` 0 at the start, from the plan, not from the program
    -- as it should be
    the guide of `nightlight` says that a follow logs a set at once, and what else its fake logs.

## 468. A settings page has no text field as a control, so a page with a place draws its own field under its rows
Kind: missing · Weight: low · Ticket: #388 · Issue: none

Fixed in round 2: `Field` is a control of `settings/controls.kl` (its view in `settings/field.kl`), in the row of the place, and
`below` of the page is empty. The text below is the state before.

`settings/controls.kl` has switch, choice, level, press, words and colours, but no field. The place needs typed text, which the themes
page also draws by hand (`parts.Field` in `below`). The field is a control of its own here, with its keys (see 464) and its list of hits
(`parts.Dropdown` in `below`). A control `Field({text, on_change, on_submit})` would keep these pages in the data form, and it is the
only one of the page's elements that is not a control.

    -- as it is
    `below` draws the field and the list of hits; the row of the place shows the name as words
    -- as it should be
    `Field` is a control of `settings/controls.kl` that can be reached from the rows, with its autofocus when a row asks for it.

## 469. A `Choice` list of 24 hours is a long list: a fixed time is a choice of whole hours, and a time between them shows in words only
Kind: awkward · Weight: low · Ticket: #388 · Issue: none

The fixed times are choices of the whole hours (the dropdown's filter is there for a list of more than eight). A time with minutes (for
example 21:30, which the user may have typed into the settings file) is kept and shown in words, but the list cannot pick it again, so
the choice shows `-1` (none) with the words of the time. Half hours would need 48 entries in the same list.

    -- as it is
    `Choice` with `chosen = -1` and `none = "21:30"`: the list does not show which entry is near
    -- as it should be
    the dropdown takes a `none` that is also a place of the list, or the guide of `parts.Dropdown` says how to show a value between its entries.

## 480. `kachel/apps` starts a program in a headless run without niri with `Ok`, where its guide says `Err` for no niri
Kind: bug · Weight: medium · Ticket: #390 · Issue: none

`apps.start("firefox", [])` with no `--fake niri` and no `NIRI_SOCKET` answers `Ok` and logs nothing. The guide says an `Err` names "no niri (`NIRI_SOCKET` is not set)". The dock therefore shows no reason for a pinned program that cannot start, and the test of "no niri" can only check that the icon stays.

    -- as it is
    apps.start answers Ok; the program does not start; no warning
    -- as it should be
    Err "no niri: NIRI_SOCKET is not set", as the guide says, also in a headless run

## 481. `kachel/niri` has no action to close a window
Kind: missing · Weight: medium · Ticket: #390 · Issue: none

The dock's "close all" needs to close the windows of a program. `kachel/niri` has `focus_window` and `spawn`, but no `close_window`. I used `niri.spawn(["niri", "msg", "action", "close-window", "--id", ID])`, which is what the session menu does for quit. That call is not checked by niri's types and is not seen by the fake niri as a window action.

    -- as it is
    a program closes its windows by spawning `niri msg` by hand
    -- as it should be
    `niri.close_window(id)` as an action, with a refusal as `W0005` like the other actions

## 482. The inspector's `click` on the label of a settings row does nothing; the row's own id works
Kind: awkward · Weight: low · Ticket: #390 · Issue: none

A row of a settings page is a `Row` with `on_click` (`settings-rows-N`), and the label inside it is a `Text` with an id (`{id}-name`). `click node=#dock.on-name` answered "clicked nothing", while `click node=#settings-rows-0` turned the switch. The inspector does not pass a click on a text of the row to the row's handler, or it needs a `Text` to have `on_click` of its own.

    -- as it is
    click on the label of a row: nothing; click on `settings-rows-N`: the switch turns
    -- as it should be
    a click on a child without `on_click` reaches the nearest ancestor with one, as it does for a real pointer, and the inspector does the same

## 483. `key` is a keyword of `for`, and the error at a function named `key` does not say so
Kind: awkward · Weight: low · Ticket: #390 · Issue: none

`fn key(output: string, name: string, shift: bool)` gave "expected identifier, found `key`" at the name, and the same word in a call gave "expected expression". The error does not say that `key` is a keyword of the `for` form, which is the reason.

    -- as it is
    E0101: expected identifier, found `key`
    -- as it should be
    E0101 names `key` as a keyword (the `for ... key K do` form) and suggests another name

## 484. The statement form of `for` has no `key`, and the element form has it; the guide does not say so
Kind: docs · Weight: low · Ticket: #390 · Issue: none

In a function body `for w in windows key w.id do ... end` gave "expected `do`, found `key`". The element form (`for x in xs key k do Element end` inside a `Column`) takes the key. The language reference does not say that a statement `for` has no key.

    -- as it is
    E0101: expected `do`, found `key`
    -- as it should be
    The reference says the statement form is `for x in xs do ... end`, and that a keyed `for` is an element form only, or the error says so

## 485. I guessed `str.from_int`, which `std/str` does not have; I did not look it up first
Kind: docs · Weight: low · Ticket: #390 · Issue: none

I wrote `"#" + str.from_int(w.id)` from another language's habit. The compiler says "package `str` has no item `from_int`" and `+` on strings is refused with "use .." The string interpolation `"#{w.id}"` does what I wanted. Looking it up in `kachel doc std/str` would have saved the round trip.

    -- as it is
    E0210: package `str` has no item `from_int`; E0310 string does not support +
    -- as it should be
    The guide of strings shows that `"{n}"` gives the text of a number, or names the function that does it

## 486. A panel belongs to a surface, so a dock with no bar of its own needs a holding surface
Kind: awkward · Weight: low · Ticket: #390 · Issue: none

First version: the dock was a `shell.bar` of its own per monitor, so that the keys had a panel. Now the dock is a `Panel` in the root of the bar of its output (`dock.Host` in `bar/bar.kl`), and the panel is a surface `panel-N` of its own. The bar holds it; the guides do not say that a bar's tree must hold a panel for it to be placed, and the panel's zone and position are not in the tree of the bar.

    -- as it is
    a panel is placed by its output and its anchor; the holding bar only draws the panel's place as a zero-size node
    -- as it should be
    the guide says that a panel in a bar is a surface of its own, placed on the output of the bar, and `inspect tree` gives the place of a panel on its output

## 487. Hiding a dock is a panel that shrinks to a strip at the edge, as the dock's pill slides out
Kind: missing · Weight: low · Ticket: #390 · Issue: none

The panel keeps its position; while hidden its size is the strip of the mark (4 px) across the edge, and the pill inside it slides out and fades, after the wait of `theme.hide_wait`. A pointer on the strip brings it back. `tests/dock-hide.sh` checks the state and the pointer, and `pictures/390/dock-film.png` shows four frames of the going.

    -- as it is
    the strip is a panel size; the film strip is one picture, the frames are not checked by a test
    -- as it should be
    the inspector gives a painted place of a node, so the slide can be asserted without a picture

## 488. The launcher's terminal is a private constant, so the dock cannot start a program that runs in a terminal
Kind: awkward · Weight: low · Ticket: #390 · Issue: none

`launcher/launcher.kl` has `let terminal = ["foot"]`, which is not exported. The dock starts with `apps.start(id, [])`, so a program with `Terminal=true` gives the `Err` "needs a terminal" in words. The user has no setting for the terminal (as the launcher's own comment says).

    -- as it is
    two packages need the terminal of the user and each has its own
    -- as it should be
    one setting of the terminal, read by the launcher and the dock

## 489. A pointer drag of an icon can be driven by the inspector, with the places read from the tree
Kind: awkward · Weight: low · Ticket: #390 · Issue: none

First version: the drag had rule tests only, because the dock shared its surface name with the bar (FINDINGS 490). Now: `on_drag` on each icon, a line at the drop place, the drop writes the order (`rules.dropped_order`). `tests/dock-drag.sh` presses on the icon's centre (from `bounds_of`), moves in steps and releases; the inspector's `pointer` takes surface pixels, so the places come from the tree and not from the node.

    -- as it is
    the pointer is driven by surface pixels that the test reads from the tree
    -- as it should be
    `pointer node=#id` with a move in px, so that a drag is aimed at a node without arithmetic

## 490. Two bars on one output share the name `bar-OUTPUT`, so a second one replaces the first in the inspector and in the snapshot
Kind: bug · Weight: low · Ticket: #390 · Issue: none

Found while the dock was a `shell.bar` on the output of the bar: both were named `bar-DP-1`, and a headless snapshot kept only the second. The dock is now a panel (`panel-N`), so the case is no longer hit by the dock. Kept as a bug for any other part that opens a second bar on one output.

    -- as it is
    two bars on one output share the name `bar-OUTPUT`; the second replaces the first
    -- as it should be
    every surface has its own name, or the inspector and the snapshot keep both

## 377. A click on a switch of a row does not move the focus to the row, so a key after it acts on the row that had the focus
Kind: awkward · Weight: medium · Ticket: #423 · Issue: none

On the bar page a row is a `SettingRow`; its switch has its own click (`SwitchView`), and that click does not reach the row's `on_click`. The focus stays on the row that had it: after a click on the switch of "hide itself", Space turned "position" instead. `tests/bar-edge-page.sh` presses Down before Space now. A click on the empty part of a row does nothing either (a press at the far right of a row in the probe changed nothing); only the label, the switch and the value take it.

    -- as it is
    a click on a control of a row does the control's action, and the focus stays where it was
    -- as it should be
    the guide says whether a click on a control reaches the row (and so the focus), and whether the empty part of a row takes a click

## 378. A test that clicks the node of a row clicks only that node's own handler, not the control in its centre
Kind: docs · Weight: medium · Ticket: #423 · Issue: none

`insp click surface=W node=#bar-row-bar.hide` ran the `on_click` of the box with that id (it sets the focus) and not the switch under the centre of the box, so the test saw no change. The real pointer at the same place toggles the switch. The tests now click the switch node (`#bar.hide-switch`), as a user presses it. The guide of the inspector does not say which handler a `click node=` runs.

    -- as it is
    `click node=#id` runs the handler of the node; a control in the node is not reached
    -- as it should be
    the inspector's guide says that `click node=` runs the node's own handler, and how to click what is under its centre

## 379. The fake of BlueZ refuses a write of `Trusted`, and its answer to `GetManagedObjects` is a literal that a test must edit as well
Kind: missing · Weight: medium · Ticket: #423 · Issue: none

A trust switch on the Bluetooth page sends `Set Trusted` and the fake answers with an error, so the page shows "could not change the trust" on the row; the test checks that the write was sent and not that it worked. Changing a fake's devices for a test (`tests/bluetooth-rows.sh`) needs two edits: the object in `services.org.bluez.objects` and the entry in the answer of `GetManagedObjects` (a literal `Dict` in the fake), or BlueZ's list is not changed. No fake of a property write that succeeds exists yet.

    -- as it is
    the fake refuses `Set` of `Trusted`; a test that changes the devices of a fake edits two places
    -- as it should be
    the fake has a success for the property writes, and a fake's objects are made from one table

## 500. The 16 colours of a picture need six hue anchors written as literals in `theme/`, because `kachel/material` has no hue palette
Kind: missing · Weight: medium · Ticket: #396 · Issue: none

`kachel/material` gives a scheme of roles (primary, surface, on_surface and so on), not the hues of a palette. The family "from the wallpaper" takes its red, green, yellow, blue, magenta and cyan from six anchor colours in `theme/picture.kl`, moved toward the picture's primary. The anchors are literals, which the look's rule (colours only from `theme/`) allows, but a scheme has no way to say "the hue nearest red".

    -- as it is
    six anchor literals in `theme/picture.kl`, mixed 30 % toward `primary`
    -- as it should be
    `material` (or `std/color`) gives hue, and a function that turns a hue into a colour of a given lightness

## 501. Colours made from a picture arrive on a worker, so a start with a new picture shows the colours of the last start for a few frames
Kind: awkward · Weight: medium · Ticket: #396 · Issue: none

`material.load_picture` calls back when the read is done. The kept colours (`wallpaper-colors.json`) make a restart instant, but the first start with a picture shows the soft colours until the read lands (three `insp wait` in the probe). There is no way to say "the start waits for this value" without a `derived` value, which cannot call `load_picture` (E0510).

    -- as it is
    the start flashes the last kept theme, then the colours of the picture
    -- as it should be
    a source that a program can wait for at start, or a `load_picture` that can run in a `let` of the start (as `from_picture` does for a `derived`)

## 502. One motion for all colour glides (400 ms) cannot match the 600 ms of the picture, so the colours and the picture change in the same moment only to the frame
Kind: awkward · Weight: low · Ticket: #396 · Issue: none

The picture fades or sweeps over `theme.wallpaper_fade_time` (600 ms, as the order asks). The colours glide with `theme.motions.colour` (400 ms, the look's). Both start at the same frame, but they end 200 ms apart. A per-change motion for the colours would need a second `~` on every colour, which the look does not have.

    -- as it is
    `colour` is one motion for every colour of the shell
    -- as it should be
    a colour glide that takes the duration of the caller (`color ~ Ease(d)` where `d` is a parameter of the `derived` colour), or a named motion for a whole look change

## 503. A test that clicks a settings row by its index breaks when a row is added before it
Kind: awkward · Weight: medium · Ticket: #396 · Issue: none

Adding the family "from the wallpaper" to the themes page moved "for other programs" from row 8 to row 9. `tests/themes-palette.sh` and `tests/themes-niri.sh` click `#settings-rows-8`, and `tests/themes-mode.sh` counts six Downs to reach the mode row: all three needed an edit that has nothing to do with the feature. The rows have ids (`theme.files`, `theme.mode`), but the click uses the row index.

    -- as it is
    `insp click node=#settings-rows-N`, the index of the row
    -- as it should be
    the rows are clicked by their `id` (`#theme.files`), which is what the page gives them

## 504. The fake clock moves while `insp wait` runs frames, so a test cannot read the picture between two steps of a fade
Kind: awkward · Weight: low · Ticket: #396 · Issue: none

A `settle` after a change runs the fade to its end: after `insp wait` the old picture is already gone, and a count of pictures "during the fade" needs `clock.advance` first. The test `tests/wallpaper-colours.sh` checks the end state for this reason. A way to read a frame without running time (`insp wait clock=false`, or a step that advances the clock by a known amount) would let a test check the moment a change starts.

    -- as it is
    `insp wait` runs the motions to their end
    -- as it should be
    `insp wait` that does not move the clock, or an `insp wait` with a limit

## 505. The theming guide sends a reader to `examples/bar/wallpaper` and to `docs/guides/settings.md`
Kind: docs · Weight: low · Ticket: #396 · Issue: none

The guide "theming" says that `examples/bar/wallpaper` changes the wallpaper and its colours together, and that the settings of the bar are in `docs/guides/settings.md`. Both are outside the documentation of the binary: I did not open them (rules), so the change of picture and colours was built from the guide text and `styles` ("Images", "Schemes from a picture") only.

    -- as it is
    the guide refers to a file of the examples and a doc of the repository
    -- as it should be
    the guide shows the pattern itself (`material.load_picture` with a number for each choice, as the code in this order does)

## 506. The sweep of a change starts from the middle of the monitor, because a picture change has no place of the click
Kind: missing · Weight: low · Ticket: #396 · Issue: none

The order asks for a sweep from the place of the click. A `Shader` reads `input.pointer` only in its own box, and the wallpaper's choice comes from a settings page or a call, where no pointer place of the monitor is known. The sweep is from the centre (`theme.sizes.wallpaper_soft` is its soft edge, 240 px).

    -- as it is
    the sweep's origin is the centre of the monitor
    -- as it should be
    a call or a choice that carries the place of the click, or a `pointer` of the surface that the shell keeps for the last click

A trap found on the way: a picture that is read already (the grid of the page shows it) calls `on_load` before the first frame of a new element, and "the first value never animates", so `opacity = if ready then 1.0 else 0.0 end ~ Ease(...)` with `ready` set in `on_load`, the way of the `styles` guide, jumps. The shell sets `ready` one moment later (`theme.next_moment`, `tests/wallpaper-grid-transition.sh`). The guide should say so, or show `starting`.

## 507. A shader effect has a `state` of its own in the inspector, so a test that counts `"state":"ready"` counts the effect as a picture
Kind: awkward · Weight: low · Ticket: #396 · Issue: none

The sweep is an effect (`effect = Shader(reveal, ...)`) and the inspector gives it `"state":"ready"`. The helper `ready_count` of `tests/wallpaper-background.sh` counted every `"state":"ready"` in the surface, so it counted the effect: the helper now counts only `Image` states.

    -- as it is
    `state` appears on an image and on an effect with the same key and value
    -- as it should be
    the effect's state has a name of its own, or the inspector names the node that has it

## 508. A colour file that cannot be written is only printed, so the page does not say it
Kind: missing · Weight: low · Ticket: #396 · Issue: none

The colours of the picture are kept in `prompt/wallpaper-colors.json` of the state folder. A write that fails prints "the colours are not kept" on stderr, and the themes page says nothing. The page has `themes.problem` for the theme file, but not for this write.

    -- as it is
    a failed write of the colours is printed only
    -- as it should be
    the page shows it in the line of the theme, as it does for the theme file

## 509. A picture that is changed in place keeps the colours of its first read
Kind: missing · Weight: low · Ticket: #396 · Issue: none

`Image` reads a file again when it is written. The colours come from `load_picture` once per choice, so a picture that is overwritten in place keeps the colours of the old file until the next choice. Nothing in the shell watches the file for the colours (the directory watch of `Image` is not reachable from a `load_picture`).

    -- as it is
    the picture is read again, the colours are not
    -- as it should be
    the colours follow the file, or the page says that they were made from an earlier version of the picture

## 526. Flight mode could not be a switch of the network page: the control package imports the settings package, and the page would import the control package back
Kind: missing · Weight: medium · Ticket: #423 · Issue: none

The network page shows flight mode as a switch under Wi-Fi. `control/tiles.kl` imports `settings` to open a page, so `settings/network.kl` importing `control` closed a cycle (E0205). It is resolved: the file is now the package `flight/` (`flight/flight.kl`), which imports only the kachel packages. The control center imports `flight` and reads `flight.pending`, `flight.wanted`, `flight.flight_on()`, `flight.radios_here()` and `flight.flight_press()`. The one thing the file took from the control center was `refuse` (the line under the tile); it now calls a hook that the control center sets in its start (`flight.on_refusal(refuse)`).

    -- as it is
    the flight mode is its own package; the control center and the network page both import it; the tile and the page show the same state and press the same action
    -- as it should be
    the same, and the refusal of a press is shown by the control center through the hook

## 527. A single file of a package cannot be imported by its path, so a part of a package cannot be reused alone
Kind: docs · Weight: low · Ticket: #423 · Issue: none

`import "control/flight"` gives E0207 ("unknown package `control/flight`, looked for `./control/flight`"), although the language guide says "a single file is its own package". Only a folder is found by an import path. The guide does not say how a file is named in an import.

    -- as it is
    the language guide says a single file is its own package; an import of `dir/file` is E0207
    -- as it should be
    the guide says how a single file is imported, or that only folders are packages

## 528. The network guide describes a row "Details" of the bar's page, which the panel of the bar does not have
Kind: docs · Weight: low · Ticket: #423 · Issue: none

`kachel doc guide network` says "The bar's page has a row 'Details' for the chosen adapter while it is connected ... Address, Gateway, DNS, Speed, Signal, Band and Hardware". The Wi-Fi panel of the bar has no Details row (its rows are the switch, the wired line and the networks). The details are on the settings page of the network now, and there they come only for the values the adapter has. The guide names a page that the guide's reader cannot find.

    -- as it is
    the guide names "the bar's page" with a Details row, and the Signal and Hardware values
    -- as it should be
    the guide names where the details are shown (the settings page, or the panel), and which of the values a page shows

## 529. A settings field has no password form, so a password needs a flag of the shared control
Kind: missing · Weight: low · Ticket: #423 · Issue: none

The `Field` control of `settings/controls.kl` showed the text in clear at rest and while typed; the hidden network's password must show dots and stay masked. I added `secret: bool` to `FieldSpec` (at rest: dots; the editing field is `parts.Field` with `secret`), and `secret = false` in the literals of `settings/day.kl` and of `field_in`. A record literal must name every field, so each new field of a spec touches every place that builds one. The same happened with `inside` on `Setting` (the indent of the rows of a fold): 70 literals in the settings folder gained `inside = false`, which touches the pages of other agents too.

    -- as it is
    a Field is plain text; a password field is a custom component in the page
    -- as it should be
    the Field control has the password form as an option, and a record with a default for a new field

## 530. The fake of NetworkManager has no address, gateway or DNS for the connected adapter, so those rows cannot be shown in a test without a new fake
Kind: missing · Weight: low · Ticket: #423 · Issue: none

`fakes/network.json` gives the Wi-Fi device `Ip4Config` "/", so `kachel/network.details` has no addresses, gateways or DNS. The page shows a row only for a value it has (address, gateway, dns), so the row is left out there. For the test of the rows I wrote `fakes/network-addr.json`: an `IP4Config` object with `AddressData`, `Gateway` and `NameserverData`. Its encoding was worked out by trying, as no guide gives the D-Bus types of these properties.

    -- as it is
    a fake with an address exists only by hand; the D-Bus types of the address properties are not in a guide
    -- as it should be
    the network fake has an adapter with an address, and the guide gives the types of the address properties

## 531. A row of a settings page has no node id of its own, so a test clicks its control, and a row cannot be clicked by its name
Kind: awkward · Weight: medium · Ticket: #423 · Issue: none

`SettingRow` gets the id `settings-rows-N` (its place in the page), and the node ids of its parts are `{s.id}-name`, `{s.id}-note`, `{s.id}-switch`, `{s.id}-fold`, `{s.id}-choice`. The press of a `Press` control had no id; I gave it `{s.id}-{n}-press` with its place `n` among the controls of the row (`PressView` in `settings/controls.kl`), so a test can click the press of a found device; a setting with three presses (the dock pins) needs the place. A row with no control (a `Words` line) can only be found by its text.

    -- as it is
    a row is `settings-rows-N`; its controls have ids built from the setting, a press had none
    -- as it should be
    every control of a row has an id built from the setting, and the row has one too

## 532. An open dropdown takes the pointer, so a key that opens one in a test hides the drag that comes after it
Kind: bug · Weight: medium · Ticket: #423 · Issue: none

`tests/bar-calm.sh` pressed Return on the focused row "position" after the picture of the page, which opened its dropdown; the pointer then went to the dropdown, the drag of "prompt" never started, and the picture showed no drag at all. The test had no check for the drop line, so the picture was taken without one. The test now presses nothing before the drag and checks `bar-drop-line` during it.

    -- as it is
    a key that opens a dropdown takes the pointer without a sign, and a drag under it is silent
    -- as it should be
    a test that drags checks its drop line (as it does now), and the guide of the surfaces says that an open list takes the pointer

## 533. A name of a `let` or a `fn` in one folder of a page is shared by every file of that folder, so the same name in another page file is E0202
Kind: awkward · Weight: low · Ticket: #423 · Issue: none

`settings/` is one package: `start_editing` in `settings/network.kl` clashed with `start_editing` in `settings/day.kl` (E0202), and the call then used the other function (E0302, "expected 0 arguments"). The check says "first defined here", which points at the other file, so it is found. A page file of the settings needs names that no other page file uses.

    -- as it is
    all files of a folder share one namespace; a name used twice is reported, and a call then resolves to the other function
    -- as it should be
    the guide says that a folder's names are shared, and the message of a call to a clashing name says which one it used

## 534. The page of the network shows the joined network's signal from the details, which exist only while the adapter is connected
Kind: docs · Weight: low · Ticket: #423 · Issue: none

The joined network's note reads "connected, 81 %" from `nm.details(adapter).signal`. The guide of the network says `signal` is "percent, Wi-Fi only" and that `details` is `Some` only while the adapter is `Connected`; it does not say whether `signal` is set for a network that is connected but without a reading. The page shows "connected" when the reading is missing.

    -- as it is
    the guide gives the signal of the details; whether it is missing while connected is not said
    -- as it should be
    the guide says when the signal is missing

## 535. The Bluetooth page's connect that BlueZ does not answer keeps "connecting" forever, and the guide does not say how long BlueZ's call waits
Kind: docs · Weight: low · Ticket: #423 · Issue: none

With `fakes/bluetooth-hang.json` (the Connect of a device never answers) the row says "connecting" after 20 s of the fake clock, too. The Bluetooth guide says a call has a time limit (the dbus guide says `NoReply` when the limit passes). The row does not change to an error at that limit, and the guide does not say what the page shows when the answer never comes.

    -- as it is
    the row says "connecting" while the call is open; the time limit of the call gives NoReply; the page does not show it
    -- as it should be
    the guide says which time limit a connect has, and the row shows the refusal when it passes

## 470. `kachel doc guide time` does not exist: the time of a service is in the `services` guide
Kind: docs · Weight: low · Ticket: #389 · Issue: none

The part's order names the guides `http`, `time` and `styles`. `kachel doc guide time` answers E0031 ("no such guide"), and the list of the guides has no `time`: `std/time` is a section of `services` ("Async, sources and std/time"). Found by reading the list, then the section.

    -- as it is
    the order names a guide that the list does not have; the time is read from `services`, and nothing says so
    -- as it should be
    either a guide `time` or a pointer in the list of the guides: "std/time: see services"

## 471. `settle` does not move a fake clock, and `clock.advance` does: a timer that is due in a minute never fires under `settle`
Kind: docs · Weight: medium · Ticket: #389 · Issue: none

The test helper `settle` (tests/lib.sh) is written as "the fake clock moves to the next due event" (FINDINGS 384). In a run with a timer of 60 s pending (a `time.after` of the weather, armed in a handler), 40 `settle` calls left the clock at 14:32 and the timer did not fire; the same timer fired on `insp clock.advance by=61000`. The inspector's `clock.advance` is named in the tests (osd-timeout.sh) but not in the guide of the inspector that the part reads.

    -- as it is
    `settle` does nothing to the clock when the only timer is a long one; the way to move the clock is `clock.advance`, found in another test
    -- as it should be
    the inspector's guide names `clock.advance by=MS` and `settle=true`, and says which one moves a timer

## 472. `start_shell` writes the log of the fakes only for four services, so a test of an `http` fake has no log
Kind: awkward · Weight: low · Ticket: #389 · Issue: none

tests/lib.sh adds `--fake-log` only when the run has a fake of niri, files, D-Bus or brightness (`case "$*" in *niri=*|*fs=*|*dbus=*|*brightness=*)`). The weather test had `--fake http=...` and `fake_log http` answered E0010 (see FINDINGS 466); the lines were in the log file all along. The part added `*http=*` to the case (one word of a shared file). The helper should take every fake.

    -- as it is
    a list of four services in the helper; the next service added by a part is missed again
    -- as it should be
    `start_shell` gives `--fake-log` for every `--fake` it is given

## 473. A name `key` is a parse error as a parameter or a record field, and the error does not say that `key` is a keyword
Kind: awkward · Weight: low · Ticket: #389 · Issue: none

FINDINGS 483 says it for a function named `key`. The same word fails as the field of a record type (`type Cache = {at: int, key: string}`) and as a parameter (`fn forecast_for(c: Cache, key: string)`): both give E0101 "expected identifier, found `key`", which does not name the keyword. The field was renamed `spot`.

    -- as it is
    E0101 "expected identifier, found `key`" at the field and at the parameter
    -- as it should be
    the message says that `key` is a keyword of `for`, as the guide of the language should list the reserved words

## 474. `range(a, b)` is a Range, not an array: `array.fold(range(..), ...)` and `array.map` on it are E0301
Kind: docs · Weight: low · Ticket: #389 · Issue: none

The first version of the ordinal of a date folded over `range(1, month)` with `array.fold`; the check said "expected [a], found Range". The language and the `range` of `for` allow the loop, but the guide of `std/array` does not say that a range is no array, and there is no function that makes the array of a range. The part uses a recursion instead (`dates/dates.kl`, `days_before`).

    -- as it is
    a Range and an array are two types; the error names the types, and nothing says how to make an array of a range
    -- as it should be
    the guide of `std/array` says a range is no array, and gives the way to one (or a `std/range` function)

## 475. `elif` reads as a name, so the error is "undefined name `elif`"
Kind: awkward · Weight: low · Ticket: #389 · Issue: none

A colour chose `if a then x elif b then y else z end` (as in several languages). The check says E0201 "undefined name `elif`", at the word, and does not say that the keyword is `elseif`. The guide uses `elseif`, so the error is the only place the mistake shows.

    -- as it is
    E0201 "undefined name `elif`"
    -- as it should be
    "there is no `elif`: write `elseif`" (a hint next to the undefined name)

## 476. A component named `Panel` in a package shadows the surface element `Panel`, and the errors show up in another file
Kind: bug · Weight: medium · Ticket: #389 · Issue: none

The part defined `component Panel({wait})` in `panels/calendar.kl`. `panels/stage.kl` of the same package uses the surface element `Panel` (`Panel { id = ..., position = ..., ... }`), and `kachel check` then reports "`Panel` has no prop `id`", "`Panel` takes no children" and "missing required prop `wait`" in `stage.kl`, at the lines of the surface, not at the new component. The name is the package's: a component of a package takes the name of a built-in element for the whole package.

    -- as it is
    the package's component hides the element of the same name in every file of the package; the error is in the other file
    -- as it should be
    a component that has the name of a built-in element is an error at its own declaration, saying it hides the element

## 477. An enum variant and a component of one package share one name: `Cloud` of an enum and a component `Cloud` are "already defined"
Kind: awkward · Weight: low · Ticket: #389 · Issue: none

`weather/rules.kl` has `pub enum Sign` with the variant `Cloud`; `weather/weather.kl` had `component Cloud`. `kachel check` says "`Cloud` is already defined" at the enum, then E0301 at the uses in the component's arms, which read the variant as the component. FINDINGS 463 says the variants of two enums clash; this is a variant against a component, and the guide does not say that variants are names of the package as well.

    -- as it is
    variants and components share one name space in a package; the message points at the enum only
    -- as it should be
    the guide says variants are package names, and the message names both declarations

## 478. A getter of `shell.on_change` without its `end` is "expected 2 arguments, found 1" at the call
Kind: awkward · Weight: low · Ticket: #389 · Issue: none

`shell.on_change(fn() place.here, fn(p) weather.update() end)` is written without the `end` of the first closure. The error E0302 is at the call (column 3 of the line) and says two arguments are expected; the real fault is the missing `end` before the comma, a few columns to the right, which the check does not name. The forms with `end` are in `main.kl`.

    -- as it is
    E0302 "expected 2 arguments, found 1" at the call
    -- as it should be
    "a closure that is not closed: `end` is missing before the `,`" at the closure

## 479. A `Time` is shown only in the zone of the computer, so "today" and "the hour now" of a place in another zone cannot be read from `std/time`
Kind: missing · Weight: medium · Ticket: #389 · Issue: none

The weather asks the service with `timezone=auto`, so its answer gives the hours and the days in the zone of the place, and its `current.time` is the place's own clock. The shell can show a `Time` only in the zone of the computer (`time.format`, services guide: "the zone is the one of the `--fake time` file; else `TZ`; else the system's"). There is no way to ask for UTC or for a named zone, so the part reckons: the hour at the place is the answer's own time plus the age of the answer (`hours_from`), and its date is that of this hour (`days_shown`).

    -- as it is
    a `Time` has one zone for `format`: the computer's; a value in another zone must be read from the answer's text
    -- as it should be
    `time.format(t, fmt, zone)` with an IANA name (the service answers in the place's zone), or a UTC format

## 430. A Duration has no number to read: its units are ms and s only, and its division gives a Duration of the count
Kind: missing · Weight: medium · Ticket: #385 · Issue: none

The battery's time left is a `Duration`, and the page says it in minutes and hours. `kachel doc language` and the power guide do not say
how to get a count out of a Duration. The units are px, ms and s (the error names them); `min` and `h` are E0109. `float(d)`, `int(d)`,
`d * 2` and `d / 2` are E0301. `d / 60s` is accepted, but its type is a Duration, and its text is the count: 5400s / 60s shows as `90ms`.
The page reads the count from that text (`energy/rules.kl`, `count_of`), which is a workaround and not a reading of a number.

    -- as it is
    let r: float = d / 60s          -- E0301: expected float, found Duration
    print(show(d / 60s))            -- "90ms": the count, as a text
    -- as it should be
    let minutes: int = int(d / 60s) -- or a `Duration` to `float` in seconds, documented with the units

## 431. The first value of a source is not reported to `on_change`, and the guide does not say how a program learns it
Kind: docs · Weight: low · Ticket: #385 · Issue: none

The power guide says "Only a change from open to closed is a closing" and that `shell.on_change` runs its handler "on each change,
not for the value at the start". It does not say how a program knows the value at the start. A program that acts on a closing
(the lid) wrote `lid_open = false` at its start, so a lid that was open was never seen as open: the closing did nothing, and the
test showed it. The value had to be read at `start` and kept as the last seen value (`energy/energy.kl`, `lid_seen`).

    -- as it is
    shell.on_change(power.lid_closed, fn(closed) lid_changed(closed) end)  -- the start value is not passed
    -- as it should be
    The guide says: read the value at the start of the program (`power.lid_closed()`), because `on_change` does not report it.

## 432. `watch_blockers` is one switch for all its users, so one user that turns it off empties the list for the others
Kind: awkward · Weight: medium · Ticket: #385 · Issue: none

`watch_blockers(false)` empties the list of the blockers. Two users want it: the idle stages (they dim, lock and suspend while a
program keeps the machine awake) and the power page (it shows the blockers while it is open). Each turning the watch off would empty
the list of the other. Worked around: one owner (`energy.start`) turns the watch on while the page is open or `idle.watch_wanted()`
says the stages need it, and `idle` no longer calls `watch_blockers` itself. The guide should say that the watch has one owner, or
count its users.

    -- as it is
    idle:        shell.on_change(watch_wanted, fn(on) power.watch_blockers(on) end)
    power page:  shell.on_change(page_open, fn(on) power.watch_blockers(on) end)   -- turns idle's list off
    -- as it should be
    power.watch_blockers(who: string, on: bool)   -- or a counted watch: on while any user wants it

## 433. A charge limit can only be switched on or off: a threshold cannot be chosen
Kind: missing · Weight: medium · Ticket: #385 · Issue: none

`set_limit(id, on, callback)` switches UPower's limit on or off; the thresholds are those the battery has (`start` and `stop` of
`Limit`). The order asks the limit as a level, or as a choice where the hardware knows only some values. Neither can be set: the row
is a switch, and the note shows the stop threshold in words ("up to 80 %"). The check of the page is met (the limit is set where
there is one), the choice of the threshold is not, and it is not done here.

    -- as it is
    power.set_limit(id, on, cb)          -- on or off only
    -- as it should be
    power.set_limit(id, start, stop, cb) -- the thresholds that UPower's `EnableChargeThreshold`-style interface takes, with the range of the hardware

## 434. The fake log does not record a `set` event of a property
Kind: tooling · Weight: low · Ticket: #385 · Issue: none

A fake file's `set` event changes a property and announces it, but `--fake-log` writes only the calls of the shell. A test cannot show
that the change came, except by what the shell does in reaction. To see the reaction I had to trace it with a `print` in the handler.

    -- as it should be
    The fake log has a line for each `set` event of the file, such as {"FakeSet": {"name": "LidClosed", "value": ...}}.

## 435. The clock of a run with the inspector stands still until `clock.advance`, and the output of a run killed by a timeout is lost
Kind: docs · Weight: low · Ticket: #385 · Issue: none

The D-Bus guide says the `events` of a fake file "happen on the loop's clock". With `--inspect-socket` that clock stands still until the
inspector sends `clock.advance`, so a `LidClosed` event at 300 ms never happened in my first runs, and the handler was not called.
This is said in the D-Bus guide ("With --inspect-socket the clock stands still"), but not at the event. Also, a `print` of a run that a
`timeout` kills is lost: stdout is buffered, so a trace showed nothing until the run had ended normally.

    -- as it should be
    The power guide's fake example says that the clock must be advanced by the inspector when the run has one, and that prints
    are written when the run ends.

## 436. The guide names no UPower properties for the health, the cycles and the power, nor the method of the blockers
Kind: docs · Weight: low · Ticket: #385 · Issue: none

`Pack` has `health`, `cycles` and `watts`, and `blockers()` reads logind's inhibitor locks. The guide does not say which UPower
properties or which logind method they come from. The names that the fake needs (`Capacity`, `ChargeCycles`, `EnergyRate`, and
`ListInhibitors` with the tuples `(ssssuu)`) were found by trying; they are written into `fakes/power-laptop.json`.

    -- as it should be
    The power guide lists the source of each value of `Pack` and `Blocker`, and the fake example has them.

## 437. The power key is niri's, and the shell cannot take it without a change of niri's configuration
Kind: missing · Weight: low · Ticket: #385 · Issue: none

The guide says the power key needs niri's `disable-power-key-handling`, and that without it niri suspends before a bind runs. A
shell cannot write niri's configuration, so the power key of the page is words: "set by niri". The order allowed this ("say so").
Not a defect of Kachel; noted so that the user can add the two lines of the guide if they want a choice.

## 450. The zone list has no offset note: a zone's offset cannot be read from the services of Kachel
Kind: missing · Weight: medium · Ticket: #387 · Issue: none

The order asks for the time zones with the offset as the note of each (`Europe/Berlin  +01:00`). `kachel/region` gives only the names
(`zones()`), and `std/time` formats a time only in the zone of the computer (finding 479). So the list shows the names, and the offset is
not done. A binary zone file cannot be read with `std/fs` either (it reads UTF-8 text only).

    -- as it is
    region.zones(): [string]                       -- names only
    time.format(t, "%z")                           -- the zone of the computer only
    -- as it should be
    region.offset(name: string): Option[int]       -- seconds east of UTC of the zone, now
    or time.format_in(t, zone, "%z")

## 451. The language and the formats cannot be set with `kachel/region`: the page calls locale1 itself
Kind: missing · Weight: high · Ticket: #387 · Issue: none

The region guide says that the language and the formats "cannot be set here", but the order asks that the language is set where the
system allows it. The page sends locale1's `SetLocale` with `kachel/dbus` itself (system bus, `interactive` true, so polkit may ask):
`LANG=...` and the `LC_*` pairs that are set, the categories that the choice does not name kept as they are. The answer is a refusal
text, shown in words under the page. The ask and the values are the page's own code, and the region package knows nothing of them.

    -- as it is
    region.language() / region.formats()           -- read only
    -- as it should be
    region.set_language(name, formats, callback)   -- asks locale1 with the same `interactive` as set_zone

## 452. The installed locales cannot be read from a service: the page runs `locale -a`
Kind: missing · Weight: medium · Ticket: #387 · Issue: none

locale1 gives the language in use, not the locales that are installed, and no service of Kachel lists them. The page runs `locale -a`
through `std/proc` when it is shown. A headless test must put a stand-in of `locale` first on the PATH (`fakes/bin/locale`); without one
the list is the one of the machine that runs the test.

    -- as it is
    proc.spawn(["locale", "-a"], ...)              -- the program of the machine
    -- as it should be
    region.locales(): [string]                     -- with a fake of the service in the headless runs

## 453. The NixOS check of the zone reads the real `/etc` when the run has no `--fake fs`
Kind: docs · Weight: medium · Ticket: #387 · Issue: none

A run with `--fake dbus` and without `--fake fs` reads `/etc/static/localtime.mode` of the computer that runs it. On the NixOS computer of the
user this file exists, so `set_zone` answers `Fixed` without any call, and a test without the fake file system sees that answer. The region
guide says that the golden cases run on `--fake dbus` and `--fake fs`, but not that the check reads the real file otherwise. The tests of
the time page give `--fake fs` with a fake `etc/` (`fakes/region-root`, `fakes/region-nixos`).

    -- as it should be
    The region guide says: without `--fake fs` the NixOS check reads the real /etc; a test gives a fake of it.

## 454. A popup surface of a dropdown is a new surface with each key of its filter; the text of a row cannot be clicked
Kind: tooling · Weight: medium · Ticket: #387 · Issue: none

Typing into the filter of a long dropdown (more entries than its rows) makes a new popup surface for each key: `popup-1`, then `popup-2`,
and so on. A `type` of a whole text on the first surface fails after its first key, and a test must find the open popup again after
every key. Enter on the
filtered list did nothing, because the field takes Return itself: the list now chooses in the field's `on_submit`. A click on the text of a row (`#...-list-rows-0-name`) does nothing: the row
has no id of its own, so the test clicks its place on the popup surface (`bounds` of the text, then `click surface=popup-N x= y=`).
Both were seen in the zone page's test; the bar's dropdown test uses the keys of an unfiltered list only.

    -- as it should be
    The filter keeps one popup surface while it is typed into, and each row has an id (`...-row-N`).

## 455. The keys of `strftime` are not listed: `%-I`, `%P` and `%-d` were found by trying
Kind: docs · Weight: low · Ticket: #387 · Issue: none

The services guide says the time is formatted "by strftime (`%H:%M:%S`, `%Y-%m-%d`, ...)". A 12-hour clock without a zero in front and
with lower-case am or pm needs `%-I` and `%P` (`2:32 pm`); `%p` gives `PM`. Which conversions and flags exist is not said; `%-d` and `%l`
were also found by trying.

    -- as it should be
    The time guide lists the conversions and their flags, with one example of a 12-hour clock.

## 456. A keyboard layout has no short name: the bar shows what is in brackets, else the first two letters
Kind: missing · Weight: low · Ticket: #387 · Issue: none

niri gives only the names of the configured layouts (`English (US)`, `German`), not their XKB codes (`us`, `de`). The bar's module shows the
text in brackets (`US`), or for `German` the first two letters (`GE`), which is a guess. The order's module needs a short name of the layout
in use.

    -- as it should be
    niri.KeyboardLayout has `short` (the XKB layout, such as `de`), as niri's configuration has it.

## 457. The bar's clock slot has a fixed width: the clock with seconds or 12 hours is wider than it
Kind: missing · Weight: medium · Ticket: #387 · Issue: none

The slot of the clock was `theme.sizes.clock_w` (64 px) in the table of the arrangement. With seconds, `2:32:00 pm` is about 76 px. A text
cannot be measured, so the table now reckons the slot from the number of characters and the advance of one (`clock.hour_chars`), which is
right for the monospace font only.

    -- as it should be
    text.width("12:32:00 pm", size = 13px)   -- the width of a text in the font in use

## 458. A long note of a settings row pushes its label and its control out of the row
Kind: bug · Weight: high · Ticket: #387 · Issue: none

`SettingRow` puts the note with `shrink = 0` and no `max_width`. A reason of about 90 characters (the text of `zone_fixed`) took the whole
row: the label and the choice were outside the visible width, and only the note showed. The page avoids it now: the row shows one word
(`failed`, `waiting`), and the reason lies whole below the rows (`parts.Reason`, a row of words that breaks, because a `Text` is one line). The shared row should limit the note itself.

    -- as it is
    Text { id = "{s.id}-note", text = s.note, ..., shrink = 0 }
    -- as it should be
    Text { ..., shrink = 1, max_width = theme.sizes.settings_note }   -- cut with an ellipsis

## 459. A page title of more than about 18 characters is cut in the page list, and the look does not say the limit
Kind: docs · Weight: low · Ticket: #387 · Issue: none

The page "language and keyboard" (21 characters) is cut to `language and keyboa…` in the list on the left. The list's width is the look's, and
no guide says how long a title of a page may be. The page is named `language`; the keyboard layouts are a section of it.

    -- as it should be
    The settings guide names the room of a page title, or the list takes the title's full width in the look.

## 510. Imports of a package resolve from the project root: `kachel test PACKAGE` alone does not find `theme`
Kind: docs · Weight: low · Ticket: #397 · Issue: none

A new package that imports `theme` (as `themes/` does) fails with `unknown package theme, looked for the package in programs/theme`
when only its folder is tested (`kachel test programs`). `kachel test .` from the project root runs it. Neither the guide of the
packages nor the error says that the project root is where the imports are found.

    -- as it is
    kachel test programs   -- error[E0207]: unknown package `theme`
    -- as it should be
    The guide says that imports are found from the project root, and that a package is tested from there (kachel test .).

## 511. A state that an answer of a process changes reaches the page at the next frame, and `wait` does not wait for it
Kind: awkward · Weight: medium · Ticket: #397 · Issue: none

`proc.spawn` calls its callback when the process exits. The callback changed a `state` (a map of problems) and the page shows the
new row note only after a frame. A test that did `insp wait` and a short sleep saw the state changed (`state.get`) but not the text
on the page; the text came with the next frame. A test has to ask in a loop (`insp wait` inside each try), it cannot settle once.

    -- as it should be
    The settings guide says that a state changed by a callback is drawn at once, or that `insp wait` waits for the pending callbacks.

## 512. A long note of a setting row takes the room of its label: the label is cut to one pixel
Kind: bug · Weight: medium · Ticket: #397 · Issue: none

The row "light or dark" with the note "gsettings: not found" showed its label with bounds `w = 1` and an ellipsis. The label has no
minimum width, and the note and the controls take the row. The row of the page is a shared component (`settings/controls.kl`,
`SettingRow`). I moved my reason out of the note to a block under the page, so the row keeps its label; the note itself stays
unbounded.

    -- as it is
    a row: label (grow, shrink) + note + controls; a long note leaves the label 1 px wide
    -- as it should be
    the label keeps a share of the row (min_width), or the note wraps or is limited by max_width

## 514. `else if` is not Kachel: the parser says "expected `end`, found `fn`" at the next function
Kind: misleading · Weight: low · Ticket: #397 · Issue: none

`if a then b else if c then d else e end` is not accepted; the error is at the next line, a `fn`, and says nothing of `else if`. The
form that works is `else if ... end end` (the nested `if` as an expression, as `settings/themes.kl` does). The guide of the language
could name the form, and the diagnostic could say "`else if` is not a form of Kachel: nest an `if`".

    -- as it is
    programs/x.kl:114:1: error[E0101]: expected `end`, found `fn`
    -- as it should be
    error[E0101]: `else if` is not a form of Kachel, nest an `if` in the `else`

## 515. The text of a program that does not run has no "OS error" form: the guide and the message differ
Kind: docs · Weight: low · Ticket: #397 · Issue: none

`std/proc` says that a missing program gives `proc: NAME: OS error`. The text that the run gives is
`proc: gsettings: No such file or directory (os error 2)`. I matched the words "No such file" in the shell, which the guide does not
name. The guide should give the real text, or the error should carry the name of the program in a fixed place.

    -- as it is (guide)  proc: NAME: OS error
    -- as it is (run)    proc: gsettings: No such file or directory (os error 2)

## 516. A text broken into runs of 24 characters breaks words in the middle
Kind: awkward · Weight: low · Ticket: #397 · Issue: none

The include lines and the paths of the colour files are broken into runs of 24 characters (`line_pieces` in `settings/themes.kl`,
written for the niri line). A long path therefore reads `sp` / `ace`, and `spa` / `ce`. The page has no way to break a text at the
spaces of a path, and a path has none. A row that wraps at the characters of the word, or a break at "/" and at spaces, would read
better. The niri line already had this form; it is kept as it was.

    -- as it is
    include "/tmp/.../state with a sp
    ace/prompt/niri-colors.kdl"
    -- as it should be
    a wrap that breaks after "/" and at spaces, and mid-word only when a piece is longer than the column

## 517. kitty has no `--debug-config`: a config is checked only through its own loader, and the guide names neither
Kind: missing · Weight: low · Ticket: #397 · Issue: none

A check of a kitty config without a window is not named in the docs of the project. The installed kitty has no `--debug-config`
(`Unknown flag`). Its own Python loads a file with `kitty +runpy` and `kitty.config.load_config(PATH)`, which reads the `include`
of the file and gives the colours (checked here for the colour 1 and the ground). ghostty has `+validate-config`, which
reports a bad value and exits 1. foot, alacritty and GTK are not installed here, so their files were not checked by their
programs.

    -- as it should be
    A check of each program's file, without a window, is in the guide of the themes or of the services (the commands above).

## 518. A test that needs a program to be missing from the PATH builds a folder of links to every other program
Kind: tooling · Weight: low · Ticket: #397 · Issue: none

`gsettings` is installed on the test machine; the test for a missing one has to run with a PATH that lacks it. The test links every
program of the PATH except that one into a folder of its own (`tests/programs-gsettings-missing.sh`). `tests/lib.sh` has no helper for
it, and each such test would repeat the loop. A `without_program NAME` helper in `tests/lib.sh` would fit.

    -- as it should be
    tests/lib.sh: without_program NAME   -- a folder of links to every program of the PATH but NAME, for the PATH of the run

## 519. A settings row has an id that `find` does not report: its controls have the ids that tests can find
Kind: docs · Weight: low · Ticket: #397 · Issue: none

`kachel inspect find id=theme.program.foot` finds no node, while the row is there. The row is found by its number (`#settings-rows-N`),
and its controls by their ids (`theme.program.foot-switch`, `theme.program.foot-1-press`). The row id is only the id of the setting
in the page's data. The settings guide (or the test helpers) should say which ids a test can find.

    -- as it should be
    The settings guide says: a row is clicked by `#settings-rows-N`; a control is found by its own id.

## 420. The network guide sends to files of the repository: `examples/bar`, `tests/golden`, a Rust test and `docs/guides/dbus.md`
Kind: docs · Weight: medium · Ticket: #384 · Issue: none

The network guide names the sample bar (`examples/bar`) for the page, the fake files `tests/golden/run/network_wireguard` and
`tests/golden/inspect/bar_vpn_import`, the Rust test `crates/kachel-cli/tests/network_vpn.rs`, and `docs/guides/dbus.md` ("Fakes and
the real bus") for the service `org.kachel.Nmcli`. A program that is written from the binary cannot open any of them, and the guide
gives no copy of what they contain. The fake of the network is shown in the guide (a minimal one), but not the fake of a VPN, of a
hotspot or of a profile with addresses.

    -- as it is
    "The golden cases are `run/network_hotspot` ... The sample bar has the row ..."
    -- as it should be
    The guide gives the minimal fake for each feature it names (a VPN, a hotspot, a profile with addresses), in the guide itself.

## 421. The hotspot's reason stays "the adapter is not read yet" on a computer whose Wi-Fi adapter is read but has no permission to share
Kind: bug · Weight: medium · Ticket: #384 · Issue: none

With a fake whose Wi-Fi adapter is read (and connected) but whose `GetPermissions` has no `wifi.share.protected`, `hotspot_ability`
answers `Unable` with "the adapter is not read yet", and it never changes. The reason is false after the adapter has been read, and
a user reads it as "wait". The guide says "Before the adapter and the permission are read it is `Unable`", so the reason of a read
permission that is absent should say so.

    -- as it is
    hotspot_ability("") -> Unable("the adapter is not read yet")   -- adapter read, permission absent
    -- as it should be
    hotspot_ability("") -> Unable("this computer may not share its Wi-Fi")  (or the reason of the missing permission)

## 422. A secret field's text is shown by `state.get` once the field has taken Return, though the guide says it is hidden
Kind: awkward · Weight: medium · Ticket: #384 · Issue: none

The surfaces guide says the text of a secret field is hidden "while a secret field holds it". A `state` that keeps the typed text
(`hs_password`, the field's `text`) was shown in full by `state.get path=network` after Return, while the field was still in the
tree at rest (dots). The test that checked "the password is in no state" failed for it. The page now hands the password to the call
at Return and empties the state there (as the hidden network's join does), so the state holds it only while the field has the keys.
The guide should say for which moments the state is masked.

    -- as it is
    state.get shows the raw text after Return, the field at rest still in the tree
    -- as it should be
    The guide says: "the state is masked while the field has the keys; after Return it is not" (or the masking follows the field)

## 423. No random source: a hotspot password cannot be suggested
Kind: missing · Weight: low · Ticket: #384 · Issue: none

The order asks that a suggested password is offered when the password of a hotspot is empty. The std packages of the guides
(`services`, `std/json`, `std/re`, `std/time`, `std/proc`, `std/fs`) give no random number, and no `std` function of one is found by
`kachel doc`. Not done: the field shows "8 to 63 characters", and the package refuses a short password in words.

    -- as it should be
    A `std/random` with a number or a string of a given length, or `std/crypto` with a generator of passwords; the guide names it.

## 424. `std/fs` cannot delete a file: an empty file stands in for a removed one
Kind: missing · Weight: medium · Ticket: #384 · Issue: none

The addresses of a trial are kept in a file until the trial ends (so that a shell that ends during the countdown gives them back at its
start). When the trial ends the file is written empty, and "empty" means "none" when it is read. The guide has `fs.read`, `fs.write`,
`fs.list` and `fs.watch`; there is no delete, so a file without a use stays on the disk.

    -- as it should be
    fs.remove(path, callback) with Ok(()) or Err(text), as fs.write has.

## 425. A secret field has one node id at rest and another while it is typed
Kind: docs · Weight: low · Ticket: #384 · Issue: none

At rest a `Field` is a `Text` with the id `<id>-value`; while it has the keys (`editing`) it is a `TextField` with the id `<id>`. A test
that clicked `<id>-value` a second time, while the field still had the keys, found no node ("no node with the id"). The inspector
guide and the surfaces guide do not say that the id changes. A `find id=<id>` also finds nothing at rest.

    -- as it should be
    The surfaces guide, Text fields: "at rest the node is `<id>-value` (a text); while it is edited it is a TextField with the id `<id>`."

## 426. The list of a dropdown is a popup surface, and the guides do not say how to send it keys or clicks
Kind: docs · Weight: low · Ticket: #384 · Issue: none

A `Choice` opens its list as a `popup-N` surface (the rows are `<id>-list-rows-<i>` on it). A click or a key on the window does nothing
for the list; the test had to find the `popup-N` in the tree first, as `daynight-page.sh` does. The parts guide names the ids of the
list, not the surface that the keys go to.

    -- as it should be
    The dropdown's guide: "the list is a popup: find its surface as `popup-N` in `tree`; its keys and clicks go to that surface."

## 428. Importing an OpenVPN file goes through `nmcli`, not D-Bus
Kind: missing · Weight: medium · Ticket: #384 · Issue: none

The order says no `nmcli` unless D-Bus cannot do it. `import_vpn` of a `.ovpn` file (and `import_openvpn`) calls the service
`org.kachel.Nmcli`, which starts `nmcli connection import type openvpn file PATH` in a run that is not headless. NetworkManager's
D-Bus has `AddConnection` for an OpenVPN connection as for WireGuard, with the values that nmcli reads from the file. Not done here:
the page's import is tested with a WireGuard file only; an `.ovpn` file is not run in any test.

    -- as it should be
    An OpenVPN import over `org.freedesktop.NetworkManager.Settings.AddConnection`, with a parser of the file in the package (as the
    WireGuard import has), so that no process is started.

## 429. The guide names neither the type of the hotspot nor the values of the ability, the band, the profile's method
Kind: docs · Weight: low · Ticket: #384 · Issue: none

`hotspot()` "is the hotspot" (an `Option`, as the code shows, not said); `hotspot_ability` gives `Able`, `EndsWifi(name)`, or
`Unable(reason)` in its text only; `hotspot_bands` gives `Any`, `Ghz2`, `Ghz5` with no type name; a profile's `method` is `Automatic`
or `Manual` in the text of the guide, while the enum of `Method` has `auto` and `manual` in its own text. The types were found by
compiling the code with `kachel check`.

    -- as it should be
    The network guide gives the type of each of these (`Option[Hotspot]`, `HotspotAbility`, `Band`), and the names of the `Method` variants.

## 427. `address_from` accepts `999.1.1.1/24`: a host that is not an IPv4 address is only refused once a profile is checked
Kind: missing · Weight: medium · Ticket: #384 · Issue: none

`nm.address_from` answers `Ok` for an address whose octets are out of range. The refusal comes only from `nm.check_profile`, which needs
a profile to check, so a text that is wrong by itself (the `network address` call, before any connection is read) is not refused at
once. The package keeps its own text check in `network/addresses.kl` (`host_ok`) until the package checks the octets.

    -- as it is
    nm.address_from("999.1.1.1/24") -> Ok(...)
    -- as it should be
    nm.address_from("999.1.1.1/24") -> Err("IPv4 address 1: 999.1.1.1 is not an IPv4 address")

## 438. Matching a `nm.Problem` against `nm.Missing` fails with "expected Kind, found Problem"
Kind: docs · Weight: medium · Ticket: #384 · Issue: none

The variants of a problem (`Missing`, `Canceled`, `Password`...) are the variants of its field `kind`, not of the `Problem` itself.
`match p` with the pattern `nm.Missing` gives `error[E0301]: expected Kind, found Problem` at the pattern, which points at the wrong
thing. The code in `network/state.kl` matches `p.kind`; I did not check the guide on this point.

    -- as it should be
    The network guide says: "A problem has the fields `text` and `kind`; the variants (`Missing`, `Canceled`, ...) are the kinds."
    The error at the pattern should say: "match the kind: write `p.kind`".

## 439. A call cannot answer after an asynchronous read: `network address` starts the read and answers before the result is known
Kind: missing · Weight: medium · Ticket: #384 · Issue: none

`calls.offer` takes a function that answers `Result[(), string]` at once. `network address` needs the profile of the connection first
(an asynchronous `read_profile`), so the call answers `Ok` when the read has started, and a failure of the read (no such connection,
a rule of NetworkManager) is only noted at the page. A caller of `kachel call` cannot see that failure.

    -- as it is
    kachel call network address 10.2.2.2/24 10.2.2.1 1.1.1.1  -> exit 0, the NetworkManager rule fault shows later, at the page
    -- as it should be
    a call that waits for its asynchronous part, or the guide says that a call answers when it has started.
