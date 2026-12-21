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

## Keyboard

`on_key` is a prop of every element (`Text`, `Button`, `Row`, `Column`, `Box`): a function `fn(k) -> bool` that returns
`true` when it handled the key (ADR 0071). The record `k` has `name`, the xkb keysym name (`Escape`, `Down`, `a`), `text`,
what the key produces, and the flags `ctrl`, `alt`, `shift` and `super` (the logo key).

```kachel check
import "kachel/style" as s

component Panel()
  state open = true
  Column { style = [s.p(2)],
    on_key = fn(k)
      if k.name == "Escape" and open then
        open = false
        true
      else
        false
      end
    end,
    Button { text = "close", on_click = fn() open = false end },
  }
end
```

- Focus: a click sets the focused node to its nearest ancestor-or-self with `on_key`, or to the surface root when none has
  one. A key starts at the focused node and bubbles up through its ancestors, and each `on_key` on the way is called until
  one returns `true`. With nothing focused a key starts at the surface's root element.
- A panic in a handler stops the bubble and undoes its state writes, as a click does. A leaving node gets no key.
- There is no text field, no Tab traversal and no IME. On niri a bar takes no keyboard focus of its own, so keys reach a
  shell where the compositor gives it focus (M5-09). `kachel inspect key` sends a key headless (see the inspector guide).

The sample shell `examples/bar` (a bar per output with workspaces and a clock) is the reference for a shell project;
`kachel check examples/bar` is clean.
Reference: `kachel doc kachel/shell`.
