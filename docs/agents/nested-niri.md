# The nested niri

A niri of its own, inside a headless sway, with its own session bus. It is the place where the tests and agents run
the shell on niri without touching the session of the person at the machine (ADR 0032, amendment of #260).

## One command

    nix develop -c scripts/nested-niri.sh DIR

`DIR` must be new or empty and at most 70 bytes long (a longer one exits with 2). The command stays in the foreground until it gets SIGTERM or SIGINT,
or until one of the three servers (sway, niri, the bus) ends; then it ends the others. `DIR` gets `env`, a file of
`export` lines, written last: when it exists, the setup is ready. Source it in another shell, or run a command in
the setup and end the setup with it:

    nix develop -c scripts/nested-niri.sh DIR -- COMMAND...

The exit code is the one of COMMAND. Logs are `DIR/sway.log`, `DIR/niri.log` and `DIR/dbus.log`. If a server is not
ready within 20 s, or niri's configuration is not valid (`niri validate`), the script names the log on stderr and exits 1.

## Audio

    nix develop -c scripts/nested-niri.sh --audio DIR [-- COMMAND...]

`--audio` (before `DIR`) starts PipeWire and WirePlumber after the bus, in the same `run/`, with three virtual devices:
`speakers` ("Speakers"), `headphones` ("Headphones") and `mic` ("Mic", a source). Their logs are `DIR/pipewire.log` and
`DIR/wireplumber.log`; the setup is ready when `wpctl status` shows the three. Without `--audio` nothing changes. The
audio tests run without a compositor: `scripts/private-pipewire.sh DIR [-- COMMAND...]` starts the bus, PipeWire and
WirePlumber alone (the shared start is `scripts/audio-servers.sh`). Inside the setup, `wpctl` and `pw-cat` drive the devices.

## Start the bar

    set -a; . DIR/env; set +a
    mkdir -p DIR/app && cp -r examples/bar DIR/app/bar
    nix develop -c cargo run -p kachel-cli -- run --inspect-socket DIR/app/inspect.sock DIR/app/bar

The output of niri is `winit`; the bar is `bar-winit` in the inspector (`kachel inspect --socket DIR/app/inspect.sock tree`).
`niri msg -j workspaces` gives the workspaces the bar lists as `ws-N` buttons.

## Click, type, screenshot

- Screenshot: `grim -o winit -t png FILE` (with the variables of `env`).
- Click and type: the test `tests/nested_niri.rs` uses the virtual pointer of niri (`zwlr_virtual_pointer_manager_v1`) on
  `WAYLAND_DISPLAY` of `env`, and `wtype TEXT` for the keys, without a delay between them: a letter of a fast sequence
  must not be lost (fixed in #260, see ADR 0032).
- A key binding of niri: press Escape on sway's display (the other `wayland-*` in `run/`) with `wtype -s 300 -k Escape -s 300`; a
  virtual keyboard on niri itself does not reach the bindings, and niri reads every first key of `wtype` as Escape.
- Keys go to the focused window: wait until `niri msg -j windows` reports `is_focused` for the window.

## The bus

    dbus-send --session --print-reply --dest=org.freedesktop.DBus / org.freedesktop.DBus.ListNames
    dbus-monitor --session

`env` sets `DBUS_SESSION_BUS_ADDRESS` to the bus of the setup. `DBUS_SYSTEM_BUS_ADDRESS` points at a socket that nothing
listens on, and the bus has no service directories: nothing is started on it.

## What does not work nested

- `xwayland-satellite` is off (not in the devshell); Xwayland windows do not exist.
- The output is the winit output of niri: a fixed 1280 by 800, scale 1, no outputs plugged in or out by hand.
- Animations are off in the configuration of the setup (`animations { off }`).
- Hardware EGL is not there: niri falls back to software EGL (`__EGL_VENDOR_LIBRARY_DIRS` of `KACHEL_MESA_EGL` and
  `LIBGL_ALWAYS_SOFTWARE=1`, for niri only). The DMA-BUF feedback falls back to version 3 (a debug line in `niri.log`).

## Time and memory

Measured in the container (2 cores, 4 GB) with the bar running (ADR 0032 amendment of #260): the setup is ready in
a few seconds; the bar is drawn 1.2 s after `kachel run` starts; the sum of the proportional memory (Pss) of sway, niri,
the bus and kachel is about 225 MB (sway 12 MB, niri 117 MB, the bus 1 MB, kachel 95 MB). A run of the bar test of
`nested_niri` takes about 4 s (the five tests about 10 s).
