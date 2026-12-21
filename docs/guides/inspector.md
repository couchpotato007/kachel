# Inspector

`kachel inspect` asks a running shell over its socket for its tree, its state and screenshots.

## Inspector (`kachel inspect`)

A shell answers requests on a socket (SPEC 11.2, ADR 0031, ADR 0032), opened with its first surface at
`$XDG_RUNTIME_DIR/kachel/PID.sock` or at `--inspect-socket`. The golden `tests/golden/inspect/sample_bar` is a session
of `examples/bar`: its `cmd` starts the shell, its `steps` file runs one request per line.

- `kachel inspect [--socket PATH | --pid PID] METHOD [key=value ...] [--out FILE] [--json]`: without a socket the only
  one in the directory is used (`E0011` if none, `E0012` if several). A value is JSON, else a string.
- `tree [surface=NAME]`: the scene of each open surface, named `bar-OUTPUT`, as an outline; the JSON gives each surface its `frames` and its `layout` (`full`, or `reused` when the last frame kept the previous layout, ADR 0064).
- `state.get path=P` and `state.set path=P name=N value=JSON`: the `state` and `derived` values of the component at `P`.
- `screenshot surface=NAME [node=P] --out FILE.png`: the frame, or the part a node covers. A node path is `0` (the
  surface root), then child indices: `0/0/2` is the third child of the root's first child.
- `click surface=NAME x=X y=Y` or `node=P`: runs the `on_click` of the topmost node at the point (logical pixels), or of
  the node. A panicking handler has its state writes undone and is reported; its actions stay.
- `pointer surface=NAME x=X y=Y` or `node=P`, `action=move|down|up|leave`: drives the hover and pressed state of a
  surface; `up` over the pressed node runs its handler as `click` does. The result lists the hovered paths and the
  pressed and clicked paths. A change of the hovered paths calls the `on_hover` handlers of those nodes (the surfaces
  guide).
- `key surface=NAME key=KEYSYM [text=T] [mods=ctrl,alt,shift,super]`: delivers a key as the keyboard would, to the focused
  node and up through its ancestors (the `on_key` handlers of the surfaces guide). `key` is the xkb keysym name and is
  required. The reply lists `handled_by`, the path of the node that returned `true` (or null), and `focused`, the path of
  the focused node (or null for the surface root). An unknown modifier is `E0033`. In a `steps` file a line `key ARGS` is
  this method.
- The scene marks the focused node with `"focused": true`; no other node carries the key.
- Popups are surfaces (the surfaces guide): `popup-N` with `kind`, `parent`, `position` and `grab` in the tree. A press
  on a surface (a `click`, or a `pointer` `down`) outside a grabbing popup dismisses it, and the reply gets `dismissed`:
  the names of the popups dismissed, in call order, and no press or `on_click` runs. `key` with `Escape` on a popup
  dismisses it when no handler took the key; its reply gets `dismissed` with the one name.
- Panels are surfaces too (ADR 0073): `panel-N` with `kind` `panel`, `parent`, `output`, `position`, `keyboard` and
  `exclusive_zone` in the tree. A `click` on a panel's button or a `key` reaches it like any surface.
- `fake.log service=niri`: the actions the fake niri recorded so far. `time.advance ms=N`: moves a fake clock (`E0014`
  with a real one). With `--inspect-socket` the fake clock moves only this way, and the run ends when killed.
