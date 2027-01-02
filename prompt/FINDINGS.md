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

## 39. A panel does not take the font of the tree it is written in, and no guide says whether it does
Kind: docs · Weight: medium · Ticket: #361 · Issue: none

The stage and the floating surface are panels, so the text of the control center came in the bundled font, while the bar
(`theme.face`, a `Row` with `font = "Cascadia Mono"`) shows its text in Cascadia Mono. The styles guide says that `font` is
inherited "until one sets its own", and the surfaces guide says that a panel is a surface of its own; neither says whether the
inheritance crosses a surface. The fix is `theme.face` at the root of each panel (`panels/stage.kl`, `parts/floating.kl`), which
the tree shows as `"font":"Cascadia Mono"` on each text.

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

A mistake of the program, not of Kachel: the surfaces guide says that the children of a window are laid out in the size
the compositor gives, and to use `grow` and `align_self = Stretch`. The settings window did that, but its page held more
than the window's height, so the content was taller than the window and the status line stood under it. A page is a
`Scroll` of the height of its place now (`theme.sizes.settings_body`), and the window is 480 px high by default so that the
look page fits. The text was misread: a child that stretches to the window does not shrink a content that is taller than it.

    -- as it is
    the body holds a page as tall as its content, so the window cannot fit it and the status line is under the window.
    -- as it should be
    the window gives the body its height, and the page takes the rest of it (the guide says so already).

## 71. A font cannot be chosen at run time: the project has one family, and a name that is no family is drawn in DejaVu
Kind: missing · Weight: high · Ticket: #362 · Issue: #406

The look page should offer monospaced fonts. `fonts/` holds three files of one family, Cascadia Mono. With
`font = "Cascadia Mono Light"` (a weight as a name), the check gives W0018 "the font Cascadia Mono Light is not in the project"
and the bundled DejaVu Sans. Finding 7 says the same of a computed name. A choice therefore needs one literal per font in
`fonts/`, and there is one font. The font row is left out of the look page. The detour is to bundle a second monospaced
font in `fonts/`, which is not this ticket's to do.

    -- as it is
    font = "Cascadia Mono Light"     -- W0018, the text in DejaVu Sans
    -- as it should be
    a face that a name chosen at run time selects among the fonts of `fonts/`, or a list of the fonts the project has.

Round 2: the look page offers the two fonts that the documentation lets a program name: `Cascadia Mono`, a family of
`fonts/`, and `font = ""`, the bundled DejaVu Sans. Those are a fixed list of two, as the docs offer no list of the fonts
that are installed, so a program cannot offer the fonts of the computer.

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

## 75. A dialog's question runs out of its window with no ellipsis, as its text has no width
Kind: bug · Weight: medium · Ticket: #362 · Issue: none

`parts.Dialog` draws its question in a `Text` without a width. In a window 720 px wide a question of 95 characters ran past the
window's edge, and its last words were cut by the edge. The styles guide says a text wider than its box ends in "…", but the
box of this text is its own width. The question was shortened. Also the lines of the page's problem text needed a
`max_width` of their own.

    -- as it should be
    the dialog takes a `max_width`, and its question is cut with "…" or wraps, as a text of a row does.

## 76. A list has a width given as a number, so it cannot fill its column, and a narrow window cuts its rows
Kind: missing · Weight: medium · Ticket: #362 · Issue: none

`parts.List` and `parts.Field` take a fixed width (280 px for a field). The settings window is one the user can tile. At the
smallest window (560 px) a list of 450 px ran past the window, and the notes of its rows were cut with no ellipsis. The list is
314 px now, which leaves the page narrow at the default size (720 px). The program cannot read the size of the window it is in,
so a width that fills the column is not possible. `Field` got a `width` parameter, as a small change of `parts/field.kl`.

    -- as it should be
    a list or a field that takes the width its parent gives (`grow`, or `align_self = Stretch` in a row), or a way to read
    the size of the window.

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

## 81. A scroll cannot take the height that its window has left, so a page of a resizable window has a fixed height
Kind: missing · Weight: medium · Ticket: #362 · Issue: none

The settings window should let its page area grow with the window, with the status line at the foot. A `Scroll` takes the
height of its content, and `grow`, `shrink` and `align_self` on the `Scroll`, its row and its column did not shrink it under
the window's height: the tree kept the content's height, and the status line stayed below the window. The page is a
`Scroll` of a fixed height (`theme.sizes.settings_body`, 380 px), and the default window is 480 px high so that the look
page fits at its default size. At the smallest window (560 by 340) the status line is out of the window. A resized window
does not grow the page.

    -- as it should be
    a `Scroll` with `grow = 1` takes the height left by its siblings, and a status line stays at the foot at any size.
