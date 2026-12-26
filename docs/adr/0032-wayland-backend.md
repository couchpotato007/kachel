# 0032: The Wayland backend: layer-shell, wl_shm and the test on sway

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-19)
Extended by ADR 0100 (axis events, #252): the wheel and the touchpad move a `Scroll`.

## Context
M2 ticket #30 presents the bars on a real Wayland compositor, niri first. ADR 0030 fixed the seam (`SurfaceBackend`, the frame
model with damage) and ADR 0031 the inspector and its click path. This ADR fixes the Wayland client, the parameters of the
layer surfaces, the frame pacing, where the outputs come from, and how the backend is tested without niri (the container has
none).

## Decision
1. **Client.** `smithay-client-toolkit` 0.21 (sctk) with its default features off: keyboard support (`xkbcommon`) needs a system
   library, and the backend uses the pointer only. `wayland-client` 0.31 (the pure Rust backend, no libwayland). `calloop` 0.14 is
   the loop of ADR 0025, the one sctk uses too.
2. **Crate.** `crates/kachel-wayland` implements `SurfaceBackend`. `start(runtime)` inserts the connection as a calloop source of
   the runtime's loop (`Generic` over the file descriptor, level-triggered); the callback reads and dispatches the events. The
   loop sleeps on the descriptor, so an idle shell wakes for nothing. The run is kept alive while connected
   (`Runtime::keep_alive`).
3. **Layer surface per bar.** Layer `Top`, namespace `kachel`, anchor `Top` (or `Bottom`) with `Left` and `Right`, size
   `(0, height)`, exclusive zone = height, keyboard interactivity `None`. The compositor gives the full width of the output, which
   the bar takes as its logical width; the configured size is used for layout.
4. **Scale.** The integer scale of the output: `set_buffer_scale(round(scale))`, and the buffer is the logical size times the
   scale (the painter does the multiplication). Fractional scale and a change of scale are not followed yet.
5. **Frames.** A frame is committed with a frame callback, and a bar has at most one frame in flight. `ready(id)` gives the
   logical size only when the bar is configured and its last frame has been shown; otherwise the shell keeps the damage of the
   bar (`Tree::damage`) for the next iteration. The frame is converted to ARGB8888 with `rgba_to_argb8888_in_place` and copied
   into a `wl_shm` buffer of sctk's `SlotPool`; the whole buffer is damaged.
6. **Outputs.** From `wl_output` and xdg-output: name, make, model, logical position and size, scale and transform, filled into
   `niri_ipc::Output` records, the record `niri.outputs` gives. An output without an xdg-output name is not listed. Under a
   Wayland run the outputs come from the display only: `Runtime::set_outputs` marks them external, and the answers of niri for
   the outputs are ignored from then on. The outputs are known before `main` runs, so `shell.bar` finds them (no W0007 race of
   ADR 0030). An added or removed output gives `BackendEvent::Outputs`; the shell applies it with the `each_output` rules of
   ADR 0030, so the bars of a removed output close.
7. **Pointer.** A press of `BTN_LEFT` on a bar gives `BackendEvent::Click` with the surface-local logical coordinates. The shell
   runs the same hit test and `on_click` as the inspector's `click` (ADR 0031), as a transaction, then settles and renders.
8. **Choice of display.** `kachel run` without `--headless` connects to `$WAYLAND_DISPLAY` when it is set and not empty; a failed
   connection stops the run with E0016. Without a display the run uses `NoDisplay`: each `shell.bar` is refused with E0016, the
   run goes on without the bar, and the exit code is 1. `--headless` is unchanged.
9. **Inspector.** `--inspect-socket` and the default socket work for every run; ADR 0031's E0010 for `--inspect-socket` without
   `--headless` is dropped. `kachel inspect` without `--socket` skips a socket whose process is gone (its name is a pid with no
   `/proc` entry, which is what a killed shell leaves behind). Sockets with other names are kept.
10. **Diagnostics.** E0016 "no Wayland display for the bars" (new, with explain text and goldens). W0008 is retired: the
    branch of kachel-ir that has no UI now prints E0016 too, and the registry entry is removed.
11. **Test on sway.** `crates/kachel-cli/tests/wayland_sway.rs` runs headless sway (`WLR_BACKENDS=headless`,
    `WLR_RENDERER=pixman`, `WLR_LIBINPUT_NO_DEVICES=1`, `LIBSEAT_BACKEND=noop`) with a config (HEADLESS-1 800 by 600 at the
    origin, a flat desktop colour). The shell runs with `--inspect-socket`. `grim -t ppm` checks that the bar is at the top of the
    output. A click goes through a wlr virtual pointer: a headless seat has no pointer capability without an input device
    (`swaymsg ... cursor press` does not reach a client then), so the test creates one. `swaymsg create_output` gives a bar on
    HEADLESS-2, and `output HEADLESS-2 unplug` closes it. The test is skipped with a printed reason when sway, grim or timeout is
    not on PATH; the devshell has sway and grim.
12. **niri in the container.** niri 26.04 from nixpkgs has no headless backend. Run nested in the headless sway it does not start
    (winit reports that there is no compositor), so it is not used in the test and is not in the flake.
- On Wayland a surface is rendered at `ceil(scale)` and its buffer scale is the same integer (`SurfaceBackend::render_scale`);
  the compositor scales a fractional output down. Headless keeps the scale of the output.

## Deviations
- A lost display while running ends the process with E0016 (exit code 1): no bar can be kept on it.
- A change of an output's size or scale is not followed (as in ADR 0030); the surface keeps the size it was configured with.
- A refused bar gives exit code 1 (an error), where the work order did not say.
- With `--fake time=FILE`, a Wayland run follows the fake clock as a headless run does: it ends when its timers do.
- The exclusive zone is now reserved by the compositor (ADR 0030 carried it without effect).

## Consequences
- New workspace member `crates/kachel-wayland`. The flake adds `sway` and `grim` (the test). No system library is linked.
- `Cargo.lock` gains sctk, wayland-client, wayland-protocols-wlr (dev, for the test) and their crates.
- The runtime has `loop_handle`, `keep_alive`, `set_outputs` and `refuse_surface`; the UI trait `SurfaceBackend` has `start`,
  a fallible `open`, `ready` and `take_events`, and `BackendEvent` carries outputs and clicks.
- Goldens: `shell/each_output_no_backend` expects E0016 and exit 1; `inspect/socket_needs_headless` is renamed
  `inspect/socket_without_bar` (no bar, exit 0); the fixture sockets of `inspect/several_sockets` are named `a.sock` and `b.sock`,
  because numeric names are checked against `/proc`. The golden harness removes `WAYLAND_DISPLAY`, as it removes `NIRI_SOCKET`.
- Open: fractional and changing scale, keyboard input, cursor shape (hover: amendment below), a reserved exclusive zone checked on niri. The
  acceptance items on niri (bar per output, click, idle CPU, output plug and unplug) wait for a check on niri.

## Amendment (2026-12-20, M4-09, decided by Claude, for review)
The backend handles `wl_pointer` enter, motion, leave and the left button and feeds them, in order, into the same
surface-session entry points as the inspector's `pointer` (SPEC 11.4): enter and motion move, press is down, release is
up (which runs the handler of the pressed node when the pointer is still over it), leave clears hover and pressed. The
cursor shape is the compositor's default. Other buttons and axis events are ignored.

## Amendment (2026-12-21, M4-11, decided by Claude, for review)
The backend presents the draw list, not a rendered frame, and with `KACHEL_RENDERER=gpu` it draws each bar onto a wgpu
surface on the connection's `wl_display`. libwayland is needed for that path (`wayland-backend` with `client_system`). The
decisions are in ADR 0063. The CPU path still uses the `wl_shm` buffer described above.

## Amendment (2026-12-21, M5-02, decided by Claude, for review)
Status: proposed (decided by Claude, for review).
On Wayland the frame clock of an animation is the frame callback of its surface, not a timer. `BackendEvent::Frame(id)`
reports a callback of a surface, and `SurfaceBackend::paces_frames` is true there, so the shell asks for no timer for the
next frame (`request_frame`, ADR 0067). A callback draws the surface again only while its transition runs. The callback
is requested before every present, so one callback arrives after the last frame of an animation; then the shell damages
nothing and no further frame or callback follows. Each surface follows its own callbacks, so outputs with different
refresh rates each draw at their own rate, all sampled on the one `Runtime::frame_time_ms`: the milliseconds of a
monotonic clock from the runtime's start, which a wall-clock jump does not move. Without pacing (headless) the 16 ms timer
of ADR 0067 and the fake clock are unchanged.

## Amendment (2026-12-21, M5-13, decided by Claude, for review)
Status: proposed (decided by Claude, for review).
A panel (ADR 0073) is a layer-shell surface on its output, in the same list as the bars: `open` anchors it by its position,
`set_margin` sets the margin on the anchored edges, `set_size` its size, `set_exclusive_zone` its zone (0 by default), and
`set_keyboard_interactivity` its keyboard mode. A changed panel is moved in place by `SurfaceBackend::resize` (Wayland
applies the requests and commits, and the configure brings the size); a bar is still reopened. The configure of a surface is
awaited before it is presented (`ready`), so the layer surface never gets a buffer before its first configure.

## Amendment (2026-12-21, M5-09, #116, decided by Claude, for review)
Status: proposed (decided by Claude, for review).
The Wayland backend takes the keyboard (ADR 0071). The seat's `wl_keyboard` is got with sctk's xkbcommon support, so the keymap is the one the compositor sends (the user's layout). `enter` records the bar whose layer surface has the focus and `leave` clears it. A `press_key` becomes `BackendEvent::Key` for the focused surface: `name` is the xkb keysym name (`Escape`, `Down`, `a`), `text` the utf8 the key produces (empty if none), and the modifiers (ctrl, alt, shift, super for the logo key) from `update_modifiers`. The shell delivers it on the same path as the inspector's `key` request (the focused node, the bubble, and `Escape` that dismisses a popup with an `on_dismiss`), then settles and draws as after a click. Releases and key repeat are ignored: M5 has no repeat. The keyboard focus is the layer-shell keyboard mode of the surface (ADR 0073): a bar never has it; an `Exclusive` panel has it while open; an `OnDemand` panel has it after a click into it; a `Never` panel has none. The build needs libxkbcommon: the smithay-client-toolkit `xkbcommon` feature, and the `xkbcommon` crate for the keysym names; the devshell has libxkbcommon and pkg-config, the `kachel` package has libxkbcommon as a build input, and the run path already had it. The devshell has `wtype`, which the sway test types keys with (`wtype -s 500`: the keyboard stays on the seat for 500 ms, as the client needs it to see the keyboard capability in time).

## Amendment (2026-12-21, M5-12, #119, decided by Claude, for review)
Status: proposed (decided by Claude, for review).
A popup (ADR 0072) is an `xdg_popup` of its parent: the layer surface of its bar or panel, or the xdg_popup of the popup it is in.
Its `xdg_positioner` takes the anchor and the gravity from the placement and the align (the table of the work order, unit-tested
in `kachel-wayland`), with the constraint adjustment FlipY and SlideX for Below and Above, FlipX and SlideY for Left and Right.
The gap is not an offset of the positioner: it is grown into the anchor rectangle on both sides of the main axis. A flip inverts
the anchor and the gravity and keeps the offset as given (sway does), so an offset would put the gap on the wrong side of the
flipped popup; the rectangle keeps it on both sides, as the headless positioner does.
The compositor's position is the one of the popup's configure, reported as `BackendEvent::PopupPlaced`; the shell reports it and
does not open the popup again. A popup with `on_dismiss` takes a grab (`xdg_popup.grab`) before its first commit, with the serial
of the last left-button press or key press of the backend, when its parent is grabbed too (a layer surface is; a popup is when
it grabbed). Without such a serial it has no grab. The compositor's `popup_done` is `BackendEvent::PopupDone`: the shell runs the
dismissal of the popup and its grabbing descendants, deepest first, as a press outside does (one code path); a popup whose node
is still requested is opened again at the next sync. A changed popup is moved with `xdg_popup.reposition` when the
`xdg_wm_base` is version 3 or later, with its new positioner and a token, and it is drawn again after the configure of the
reposition; otherwise it is closed and opened again. W0014 is for a compositor without `xdg_wm_base`.
Keys: sway gives a popup of a layer surface no keyboard focus, so a backend key of a surface goes to its most recently opened
grabbing popup (its descendants included) instead. The inspector's `key` is not routed. The sway test of the popups checks the
flip, the keys through a panel with an exclusive keyboard, and both dismissals. Measured on sway: the flipped popup's gap holds
with the rectangle, and with an offset it did not.

## Amendment: the nested niri (#260, M13-01)
Status: proposed (decided by Claude, for review).
Point 12 is settled: niri runs nested in the headless sway, and `scripts/nested-niri.sh DIR` starts the setup (sway, niri
and a session bus of its own, `docs/agents/nested-niri.md`). niri 26.04 and dbus 1.16.4 come from the binary cache; the
devshell has them, with libnotify and util-linux, and `KACHEL_MESA_EGL` (the EGL vendors of Mesa, for niri only). Found on
niri: its winit output is named `winit` and is 1280 by 800; a configuration it cannot read is not fatal (it runs with its
defaults), so the script checks the file with `niri validate` first; the virtual pointer of niri clicks.
Keys: `wtype` sends the keys in order, each with the keymap in effect (`WAYLAND_DEBUG` shows the keymap event before the
first press, and every press and release arrives). The lost letter is a defect of Kachel, not of wtype or niri: the answer
of an earlier edit of a `TextField` (`answer_field`, `crates/kachel-ui/src/render_tree.rs`, called from
`crates/kachel-ui/src/render_side.rs`, the answered-keys loop) takes the text of a tree that does not yet hold that edit,
and it overwrites the local text, which a later key already edited (`Ada` gave `Aa`, `d` lost). Until that is fixed the
test types with `wtype -d 150`, which hides the defect; it is not a fix.
Not tried: Xwayland (`xwayland-satellite` is off) and hardware EGL. Tests: `crates/kachel-cli/tests/nested_niri.rs` (the bar,
the click, the keys, the workspaces, the screenshot with the focused fill and the focus that moves to ws-2; the end of the
setup on SIGTERM and SIGKILL; a command's exit code and SIGTERM during it; a directory of more than 70 bytes; a
configuration that does not start). Measured in the container: the bar is drawn 1.2 s after `kachel run` starts; the
proportional memory (Pss) of sway, niri, the bus and kachel is about 225 MB; the bar test alone takes about 4 s, the
five tests about 10 s.
