# Inspector

`kachel inspect` asks a running shell over its socket for its tree, its state and screenshots.

## Inspector (`kachel inspect`)

A shell answers requests on a socket (SPEC 11.2, ADR 0031, ADR 0032), opened with its first surface at
`$XDG_RUNTIME_DIR/kachel/PID.sock` or at `--inspect-socket`. The golden `tests/golden/inspect/sample_bar` is a session
of `examples/bar`: its `cmd` starts the shell, its `steps` file runs one request per line.

- `kachel inspect [--socket PATH | --pid PID] METHOD [key=value ...] [--out FILE] [--json]`: without a socket the only
  one in the directory is used (`E0011` if none, `E0012` if several). A value is JSON, else a string.
- `tree [surface=NAME]`: the scene of each open surface, named `bar-OUTPUT` (a background is `background-OUTPUT`), as an outline; the JSON gives each surface its `frames` and its `layout` (`full`, or `reused` when the last frame kept the previous layout, ADR 0064). The first frame is there when the socket answers: on a fake clock the tree has `frames` 1 without a `clock.advance`; a change, such as a click, presents another frame.
- `state.get path=P` and `state.set path=P name=N value=JSON`: the `state` and `derived` values of the component at `P`,
  or of a package (`path=theme`, `path=main` for the root package). A `derived` value cannot be set (`E0008`).
- `screenshot surface=NAME [node=P] --out FILE.png`: the frame, or the part a node covers. A node path is `0` (the
  surface root), then child indices: `0/0/2` is the third child of the root's first child.
  Everywhere a node is named, `#ID` is the one node of the surface with this `id` (`node=#save`).
- `click surface=NAME x=X y=Y` or `node=P`: runs the `on_click` of the topmost node at the point (logical pixels), or of
  the node. A panicking handler has its state writes undone and is reported; its actions stay.
- `pointer surface=NAME x=X y=Y` or `node=P`, `action=move|down|up|leave`: drives the hover and pressed state of a
  surface; `up` over the pressed node runs its handler as `click` does. The result lists the hovered paths and the
  pressed and clicked paths. A change of the hovered paths calls the `on_hover` handlers of those nodes (the surfaces
  guide). A step that starts, moves or ends a drag adds `dragged`: the `node` and the `phase` (`on_drag`, the surfaces guide).
- `scroll surface=NAME x=X y=Y dx=N dy=N` or `node=P`: a wheel scroll at the point, by `dx` and `dy` in logical px,
  positive towards the end; at least one of them is needed. The reply has `scrolled`, the path of the `Scroll` that
  moved and its new `offset` (or null when none moved), and `hovered`, the hovered paths after the move (the surfaces
  guide, Scrolling).
- `key surface=NAME key=KEYSYM [text=T] [mods=ctrl,alt,shift,super] [repeat=true]`: delivers a key as the keyboard would, to the focused
  node and up through its ancestors (the `on_key` handlers of the surfaces guide). `key` is the xkb keysym name and is
  required. The reply lists `handled_by`, the path of the node that returned `true` (or null), and `focused`, the path of
  the focused node (or null for the surface root). An unknown modifier is `E0033`. In a `steps` file a line `key ARGS` is
  this method. `repeat=true` is a key the keyboard repeats while it is held: it moves the focus and reaches `on_key`, but
  does not click (Enter, Space) or dismiss (Escape). Tab moves the focus; Enter and Space click the focused element when it
  has `on_click`, and the reply then has `clicked`, the path of that node (#251). The reply has `scrolled` as `scroll` has
  it (null when nothing moved): a key that scrolls a `Scroll`, or a Tab that scrolls a focus into view, names it (#253).
- `type surface=NAME text=T`: types `T` into the focused `TextField` of the surface, one key press per grapheme cluster, each
  answered by the program before the next (the surfaces guide, Text fields). The reply has `text`, the text of the field now,
  and `cursor`, in clusters. It is refused with an error when no field of the surface has the focus (click the field or send
  Tab with `key` first), and for a control character: send Return or Tab with `key`. `text=5` is the string `5`. (#254)
- A `click` on a `TextField` focuses it: the tree marks the field `focused`, and the reply has `clicked` null, since a field has no
  `on_click`. A `type` after it types into the field.
- Selection (#255): `key surface=NAME key=Right mods=shift` moves the cursor of the focused field one cluster and keeps
  its anchor, so the selection grows; `mods=shift` with Left, Home or End works the same way. `key key=a mods=ctrl`
  selects the whole text, and `key key=c mods=ctrl` copies the selection. In `tree`, the field's `selection` is null, or
  `{start, end}` in clusters.
- A mouse selection: `pointer surface=NAME x=X y=Y action=down`, then `pointer ... action=move` at the other end with
  the button still held, then `action=up`. Two `down` presses on the same field within 400 ms and at most 5 px apart
  select the word under the pointer; on a real clock the time is the wall clock, on a fake clock it is the clock's.
  `click` never selects a word.
- The clipboard of a headless run (#255): `clipboard.get` answers `{"text": string or null}` (the shell prints the text,
  or `no text`), and `clipboard.set text=T` sets it to `T`, the empty text too (it answers `set`). The clipboard is
  empty when the run starts and is kept across a reload. On a display both are refused with E0043, because the clipboard
  there belongs to the user (`kachel explain E0043`).
- The scene marks the focused node with `"focused": true`; no other node carries the key. A node with a `focused` block lists it in its
  `modifiers`, with `active` while the focus is shown (after Tab, Enter or Space, not after a press).
- The scene node of a `Scroll` has `scroll`: `axis` (`vertical` or `horizontal`), `offset`, `visible` and `content` in logical
  px, and `bar`, the thumb as `{x, y, width, height}` in the coordinates of `painted`, or null when there is no bar (#253).
- The scene node of a `TextField` has `field`: `text`, `placeholder` (or null), `cursor` (in clusters) and `offset`, the
  place of the text in its box (#254). The focus is `focused` as for any node.
- A `TextField` with `secret = true` (ADR 0119) shows dots in `field.text` and in `props.text`, one for each character. Its text
  is `<secret text>` in every other answer: the tree, the errors, the logs, `find`, `clipboard.get`, `state.get` and the snapshots.
  A `Text` that shows the secret shows `<secret text>` too. `find` matches no node for a part of the secret; the field still
  matches by its type, its id and its dots. The reply of `type` has the dots.
  The answer of `call` and a picture of a `Text` with the secret are not changed; the surfaces guide has all limits.
- A node whose `starting` glide waits for its loading picture (ADR 0091, #224) has `"waits_for_picture": true`; it
  shows its `starting` values until the picture is ready or failed. `wait` does not answer meanwhile.
- Popups are surfaces (the surfaces guide): `popup-N` with `kind`, `parent`, `position` and `grab` in the tree. A press
  on a surface (a `click`, or a `pointer` `down`) outside a grabbing popup dismisses it, and the reply gets `dismissed`:
  the names of the popups dismissed, in call order, and no press or `on_click` runs. `key` with `Escape` on a popup
  dismisses it when no handler took the key; its reply gets `dismissed` with the one name. A panel with `on_dismiss` is
  dismissed the same way by a press outside it and by an unhandled `Escape` (#125). The inspector does not simulate a loss
  of keyboard focus: that comes from the compositor on Wayland only.
- Panels are surfaces too (ADR 0073): `panel-N` with `kind` `panel`, `parent`, `output`, `position`, `keyboard`,
  `exclusive_zone` and `click_through` in the tree. A `click` on a panel's button or a `key` reaches it like any surface; a
  `click_through` panel takes no click, hover, wheel or drag: a `click` at a point of it reaches nothing (ADR 0114).
- Windows are surfaces too (ADR 0099): `window-N` with `kind` `window`, `parent`, `output`, `title`, `app_id` and `min_size` in the
  tree. `window surface=NAME action=close` asks it to close, as the compositor does: its `on_close` runs, and the answer is
  `{"asked": true}`, or `false` for a window that is leaving already. Look at `tree` to see whether it closed.
  `window surface=NAME action=resize width=W height=H` gives it a size in whole logical pixels, also one below its smallest
  size, and the content is laid out in it. On a display the compositor decides the size, so `resize` is E0042 there.
- The element of `shell.window` is `host-N` with `kind` `host`: its tree says which windows it renders. It is not shown itself, so it
  has no `size` and no screenshot, and its windows have a null `output`.
- A popup with a margin (an effect with a `margin`, ADR 0083): its surface entry has `margin`, the margin on each side (absent
  without one). The `x` and `y` of `click` and `pointer`, and the `bounds` of the tree, count from the content's corner: a
  point in the margin is negative or past the content's size, and a press there dismisses the popup.
- `fake.log service=niri`: the actions the fake niri recorded so far; `match=TEXT` keeps only those whose JSON line contains TEXT. `clock.advance by=N`: moves a fake clock (`E0014`
  with a real one). With `--inspect-socket` the fake clock moves only this way, and the run ends when killed.
- `wait`, `logs` and `reload` are described in the next section.

## Waiting, the log and reloading (#122)

- `clock.advance by=N` moves a fake clock by N ms in frames; `clock.advance settle=true` steps frames until nothing moves.
- `settle` does not wait for a shader that reads `in.time`: it ends with that shader on screen, drawn at the time of the clock
  (ADR 0079, #172).
  Both are refused with E0014 on a real clock (a shell started without `--fake time=FILE`).
- `wait [timeout=MS]`: answers `{"waited": ms}` once the shell is idle, i.e. no surface's motion runs, no picture or its
  colors are read, and no timer of the program is due within a frame. On a real clock the answer comes when the shell is
  idle, while other requests keep being answered. After `timeout` (5000 ms by default) without idle it is E0035
  (`kachel explain E0035`): a repeating timer or an endless animation keeps the shell busy.
- `logs [since=N]`: the last 1000 entries of the run, each as `out: text` (what the program prints) or `err: text` (the
  warnings, errors and panic reports on stderr). `--json` gives `seq`, `time` (the run's clock in ms), `stream`, `text`,
  and `next`: pass `next` as `since` next time to get only the new entries.
- `reload`: checks the project now and installs the new generation when it has no errors, without waiting for the file
  watcher's debounce. The answer is `reload.status` after the reload; its
  `ms` is null until the new generation has drawn its first frame, and `compiled` is as the reload left it: ask `reload.status` for them. With `--no-reload` the shell refuses it.
  The socket stays open across a reload: a request sent meanwhile is answered by the new generation, and a parked `wait`
  goes on there.
- `backend`: the engine the code runs on (`running`: `interpreter` or `jit`) and the state of the change to compiled code
  (`change`: `none`, `compiling`, `done`, `refused` or `failed`). `instances` is the number the change compiled, and `reason`
  is the diagnostic of a change that was refused (W0025) or failed (W0011 for a refused construct, E0026 for a panic of the
  compile), or null. A shell that starts on the interpreter
  changes by itself (ADR 0110); with `KACHEL_CHANGE_AT=ask` it changes only when `backend.change` asks for it.
- `backend.change`: asks for the change now. The loop changes at the start of its next iteration, and the answer is the
  state as it is at once: the next request sees the result. Without `ask` there is nothing to change, and nothing happens.
  On the command line the method is `kachel inspect backend change`.

- `call target=T name=N args=[...]`: runs a function that the program offered with `calls.offer` (the guide `calls`,
  ADR 0111). Each argument is a string as typed in a shell, read as the parameter's type, or a JSON value of that type. The
  function runs as a handler does on a click: its state writes are applied and its events processed when the answer is
  sent. The answer is `{"result": VALUE}`, null for `()`; a `Result` answers its `Ok` value. Errors: E0046 (no such target
  or function), E0047 (the number or the type of the arguments), E0048 (the function answered `Err`), and a panic of the
  function as a panic error with its code, after which the shell goes on. `call.list` answers `{"pid", "shell", "functions"}`:
  the program's absolute path and each offer's target, name, parameters (`name`, null when unnamed, and `type`) and result.
- A request for `call` is not run when its caller has closed the connection, so a key pressed while the shell was frozen
  does not act later. A caller that half-closes its writing side counts as gone (decided, ADR 0111): the request is not run.
- A request waits for a running handler. An answer shows one state: the nodes, props and state of the same moment.
- `frames` in `tree` counts the frames presented.

An agent's loop: act, then wait, then look.

```sh
inspect --socket S pointer surface=bar-DP-1 x=20 y=20 action=move   # starts a 200 ms glide
inspect --socket S --json wait                                       # {"waited": 304} on a fake clock: nothing moves any more
inspect --socket S screenshot surface=bar-DP-1 --out after.png
```

On a fake clock, `wait` moves the clock itself, so the same three lines show the settled frame without `clock.advance`.

## Seeing an animation (`record`, ADR 0085, #186, #187)

- `record {do?, frames?, for?, png?, ...the parameters of the action}` does the action and answers the frames of what it
  shows. `do` is `click`, `key`, `pointer`, `scroll`, `state.set`, `type` or `window`; the other parameters are those of that
  action, flat beside `do`: `record do=click surface=bar-DP-1 node=0/1`. Without `do` the motion that already runs is
  recorded.
- `for=150ms` (or `for=2s`, or whole ms) records that long instead of until rest, more than 0 and at most 60 s, else `invalid`.
  It is for a shader that reads the time and never rests: the frames spread over it and the frame at the end is there, even
  when nothing moves. Motion that runs past the end goes on.
- The frames: the frame before the action (0 ms), then frames of the motion spread evenly over it, and the frame at rest (its
  time is `duration`). `frames` is 2 to 48, 12 by default; more is refused (`invalid`, with a message that says 2 to 48). A
  change without motion gives two frames, both at 0 ms.
- `--out FILE.png` writes the film strip: one picture with a cell per frame, each labelled with its time (`before`, `16ms`,
  ...). Each cell holds the surfaces that changed, cropped to the box of their changes (with 8 logical px around it), so
  surfaces that do not change are left out. `--json` gives `{changed, duration, frames, course, surfaces, png, w, h}` and
  writes no file; it needs no `--out`, since the JSON has the picture. Without `--out` and without `--json` it is E0024.
- The course (`course`, #187): the elements that change over the frames, in tree order per surface. Each has `surface`, `node`
  (its path in the last frame that shows it), `id` when it has one, `type`, `component` for a component, `from` and `to` (the
  first and last time it is shown), and `values`: only what changes, each a list with one entry per frame of `frames`, `null`
  where it is not shown. The values are `x`, `y`, `w`, `h` (the painted box in logical px of the surface), `opacity`, and the
  shader and effect arguments under the names `animations` gives them (`paint[0].strength`, `effect.ARG`). Numbers are rounded to
  3 decimals. An element that moves, appears or leaves only with its parent is not listed, nor one that does not change: a popup
  that closes is one entry (of its own surface). An element without a size is not listed. One that appears or leaves by itself is listed with `null` in the frames where it is not shown. The course is `[]` when nothing changed.
- `png=false` leaves out the picture: no drawing is done, the answer has `changed` (true when the course has an entry or what is painted differs, a colour that eases for example),
  `duration`, `frames` and `course`. The CLI then needs no `--out`.
- The CLI writes the course after the line of the picture, one line per element, for example
  `#slider Box bar-DP-1 0/0/1: x 4 -> 104, opacity 0.016 -> 1 (0-208 ms)`.
- If nothing changed, the answer is `{"changed": false, "duration": ms, "frames": [...], "course": []}`, the CLI says `nothing changed`, and no file is
  written.
- Popups, panels and windows that open or close during the recording are surfaces like any other: they are in the strip while they
  are shown, and a closing one stays until it is gone.
- Only on a fake clock (`--fake time=FILE`): on a real clock it is E0036 (`kachel explain E0036`), before the action is done.
- A motion that does not rest ends with E0032 after 60 s of fake time, as `settle` does: no picture is written.
- The client waits up to 120 s for the answer, as a motion of many frames takes its time on a software renderer.
- The MCP tool `record` (`kachel mcp`) takes the same parameters as flat arguments and answers the film strip as an image, then
  the JSON of the answer without the picture. Use it instead of `screenshot` to check an animation: `screenshot` shows one moment.

Workflow for an agent that checks an animation:

1. Record the action: `kachel inspect record do=click surface=bar-DP-1 node=0/1 --out strip.png` (or the MCP tool `record`).
   Look at the strip: the frames are labelled with their times, and the last cell is the frame at rest.
2. Check the numbers in `course` (`--json`, or the lines after the picture): where each element is at each frame, when it
   appears and leaves, and whether its opacity or a shader argument moves as it should.
3. A shader that reads the time never rests: record it for a fixed time, `record for=500ms --out strip.png`.
4. To check numbers only, use `png=false`: the course, `frames` and `duration` without a drawing.

```sh
kachel inspect record do=click surface=bar-DP-1 node=0/1 --out strip.png
kachel inspect record do=state.set path=Bar name=open value=true frames=4 --out strip.png
kachel inspect --json record do=click surface=bar-DP-1 node=0/1 png=false
kachel inspect record for=2s --out strip.png
```

## Finding nodes and revisions (#121)

- `find [surface=NAME] [type=T] [text=S] [id=ID]`: the nodes that match every criterion given (at least one is needed).
  `type` is the node type as `tree` writes it (`Text`), `text` a part of the node's `text` prop (case sensitive), `id`
  the node's id. Each match gives its surface, its path (the form `click` takes), its type, and its id and text when it has
  them. A node that is leaving (`exiting`, a ghost of an `if`) is still found, with `"exiting": true`. `find` and `tree`
  also report the `revision`.
- `id` is a prop of every built-in element: `Text { text = "go", id = "go" }`. It names the element for `find` and for
  agents; it changes neither layout nor paint. Two elements of one surface with the same id give W0015 (`kachel explain
  W0015`): once on stderr at runtime, and in the `warnings` of the surface in `tree`. An element that is leaving does not
  count, so an id can move from one element to the next.
- The `revision` starts at 1 and changes when the structure of the tree changes: an element appears or leaves, a `for` is
  reordered, a surface opens or closes, a reload installs new code. Text, paint, prop values and sizes do not change it,
  so a ticking clock keeps the revision; a node path stays valid while it does.
- `click`, `pointer` and `key` accept `revision=N`. When the tree has another revision, the action is not performed and the
  error is E0034 (`kachel explain E0034`), with the current revision in its data.

An agent finds a node by its id and clicks it on the revision it read:

```sh
inspect --json find id=go                 # the match and the revision, say 4
inspect click surface=bar-DP-1 node=0/0/0 revision=4
```

On a refused click (E0034), call `find` again and retry with the revision it reports. The sample bar has ids: the clock is
`clock`, the workspace buttons are `ws-N`, so `kachel inspect find id=clock` finds the clock.

## MCP server (`kachel mcp`, ADR 0074)

`kachel mcp` serves the inspector to an MCP client over stdio. Each inspector method is a tool of the same name, with the
same arguments; a `.` in a method's name is a `_` in its tool name: `state_get`, `clock_advance`, `reload_status`,
`fake_log`. The tools are `tree`, `find`, `state_get`, `state_set`, `screenshot`, `click`, `pointer`, `window`,
`scroll`, `key`, `type`, `clipboard_get`, `clipboard_set`, `clock_advance`, `wait`, `logs`, `reload`, `reload_status`,
`fake_log`. A `screenshot` comes back as a PNG image.

Two modes:

- **Attached**: `kachel mcp` finds the only running shell, `kachel mcp --attach PID` the shell of that pid, and
  `kachel mcp --socket PATH` a socket. The shell is looked up at every call, so the server can start before the shell does.
- **Headless**: `kachel mcp --headless PATH [--backend=jit|interp] [--fake SERVICE=FILE]... [--fake-log FILE] [--no-reload]`
  starts the program as a shell of its own and stops it when the client closes the connection.

Setup for a client (Claude Code), once per project:

```sh
claude mcp add kachel -- kachel mcp
claude mcp add kachel-headless -- kachel mcp --headless main.kl --fake time=clock.json
```

The workflow is the one of the sections above: `find` the node, `click` it with the `revision` that `find` returned, `wait`,
then `screenshot`. A failed tool call is `isError` with the diagnostic as JSON: `code` and `message`, and with E0034 the
current `revision`. E0011 means no shell (or none where the server looks), E0012 several shells (name one with `--attach`).
A protocol error (an unknown tool, a bad version) is an error of the JSON-RPC message, not of the tool.
