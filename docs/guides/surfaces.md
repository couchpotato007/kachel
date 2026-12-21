# Surfaces

Bars on the outputs of a shell, and the `--headless` mode that renders them offscreen.

## Shells: `shell.bar` and `--headless`

`import "kachel/shell"` opens surfaces (SPEC 10.6, ADR 0030). `Anchor` is a prelude enum: `Top` or `Bottom`.
- An open surface keeps the run alive; a finite run needs `--fake time=FILE` with `until`. Without a Wayland display
  `shell.bar` gives `E0016` and no bar, and the run exits with code 1.
- `kachel run DIR` shows the bars on `$WAYLAND_DISPLAY` (layer-shell, ADR 0032); a click runs its `on_click`. The
  bar is drawn on a GPU surface of the same display (ADR 0063).
  `kachel run --headless [--snapshot DIR]` renders offscreen: without niri there is one output, `HEADLESS-1`, 1920 by
  1080, and `--snapshot DIR` writes `bar-OUTPUT.png` and `.json` at the end.
- A bar outside the devshell needs the `kachel` package: `nix build .#kachel`, then `result/bin/kachel run DIR`. Without
  libwayland or libvulkan the run stops with `E0030` (ADR 0065). On a display kachel loads only the Vulkan drivers of the
  machine's GPU unless a `VK_*` driver variable is set (ADR 0066).
- A surface is rendered only when a binding in its tree changed or it opens: an idle shell renders nothing.

The sample shell `examples/bar` (a bar per output with workspaces and a clock) is the reference for a shell project;
`kachel check examples/bar` is clean.
Reference: `kachel doc kachel/shell`.
