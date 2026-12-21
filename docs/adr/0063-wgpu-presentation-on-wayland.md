# 0063: wgpu presentation on Wayland, frames on demand

Date: 2026-12-21 · Status: proposed (decided by Claude, for review). Implements M4-11 (#98). Amends ADR 0032 (the
Wayland backend) and ADR 0037 (the idle budget).

## Context
ADR 0060 draws a bar with wgpu into an offscreen texture and reads it back. On Wayland the bar was still copied into a
`wl_shm` buffer, so the GPU renderer had no path to the screen. The shell also rendered each bar with damage into a
`Frame` before it handed the frame to the backend, so the backend could not choose how to draw it. ADR 0037 asks that no
frame is drawn without a change and that an idle bar uses 0.0 % CPU.

## Decision
1. **The backend takes the draw list.** `SurfaceBackend::present` receives the `DrawList` and the font system, and returns
   `Result<bool, RenderError>`: `Ok(false)` when the surface cannot take the frame now (the damage stays and the frame is
   not counted), an error otherwise (the first one is kept, as before). The shell keeps the last list of each surface and
   draws its `Frame` only on demand: a screenshot or a snapshot renders it with `kachel_render::render`, and the cache
   is cleared with each new list. The headless backend only counts; the CPU path of the Wayland backend draws the list
   with `cpu::render` into the shm buffer, as before.
2. **libwayland for the GPU path.** `kachel-wayland` enables `wayland-backend` with `client_system`, so that
   `conn.backend().display_ptr()` gives the `wl_display` that wgpu's Vulkan Wayland surface needs. The devshell provides
   libwayland (Mesa's Wayland WSI needs it anyway). The client stays wayland-client with sctk; only the GPU path uses the
   raw pointers.
3. **One GPU per process.** `kachel_render::with_gpu(create, f)` runs `f` on the GPU of the thread, created by `create`
   on first use. The Wayland backend creates it with the display (`Gpu::for_wayland_display`), so the offscreen renders
   (`render`, screenshots, snapshots) use the same instance. A failure is kept and reported as E0028 at every use.
4. **Surface per bar.** (M4-12: every bar is drawn this way; the `KACHEL_RENDERER` switch is removed.) Each bar gets one `wgpu::Surface` from the `wl_display` and its
   `wl_surface`, made on the first frame. It is configured on the first frame and whenever the pixel size changes
   (logical size times the render scale).
   - Format: the first of `Bgra8Unorm`, `Rgba8Unorm` in the surface capabilities. No sRGB format is used, because the
     shaders write sRGB values. If neither is offered, E0028 with the capabilities in the message.
   - Present mode `Fifo`, `desired_maximum_frame_latency` 1, alpha `PreMultiplied` when offered, else `Auto`.
   - The bar never gets a `wl_shm` buffer in this mode.
5. **One drawing path.** `Gpu::render_into(list, fonts, view, format)` draws a list into any texture view. `render`
   draws into its offscreen target and reads it back. Pipelines and glyphon atlases are kept per texture format and are
   created on first use. A surface therefore shows the pixels that `render` reads back, with red and blue swapped; a
   test checks this on lavapipe.
6. **Frame pacing as before.** The frame callback is requested before `surface_texture.present()`, which commits the
   surface, and `frame_pending` is set. `get_current_texture` returning `Outdated` or `Lost` reconfigures the surface once
   and asks again. `Timeout` and `Occluded` skip the frame with `Ok(false)`; the damage stays and the frame is not
   counted.
7. **Closing.** A bar's GPU surface is dropped before its layer surface (`Bar.gpu` is the first field, and `close` drops
   it explicitly).

## Alternatives
- Keep the `Frame` in the backend interface and copy the GPU readback into shm: the GPU would still read back each frame,
  and the screen would get the CPU copy's cost.
- A GPU per bar: more devices and more memory for the same adapter.
- `install_gpu(Gpu)` with the GPU made by the caller: the thread-local slot then needs a second constructor path for the
  failure reason. `with_gpu(create, f)` keeps one slot and one failure path.

## Consequences
- M4-12: superseded: `KACHEL_RENDERER` and the `wl_shm` path are removed, and every bar is drawn on the GPU. The
  following was true until then: `kachel run` with `KACHEL_RENDERER` unset or `cpu` was unchanged on screen. A headless run no longer renders a bar's
  frame per change, so an unknown `KACHEL_RENDERER` is reported when a frame is taken on screen or a screenshot is
  made, not on every headless frame.
- The Wayland client needs libwayland at run time (the devshell sets it up).
- Measured on headless sway (lavapipe) with the release build of this change, `scripts/idle-memory.sh KACHEL wayland`:
  the CPU renderer 17.7 MB VmRSS and 0.0 to 0.1 % CPU over seconds 5 to 15; the GPU renderer on lavapipe 72 to 75 MB
  VmRSS and 0.0 to 0.1 % CPU. The GPU renderer's RSS is above the 40 MB idle budget of ADR 0037 on this driver; the
  budget is to be checked on real niri with a GPU, where the driver's memory differs.
- Release binary: 32.9 MB before this change, 33.1 MB after (`kachel-cli`, release, the devshell's toolchain).
- Tests: the sway test runs its scenario on both renderers (`cpu`, `gpu` with the lavapipe ICD) and both backends; the
  bar's frame count does not move over one second of idle time. `an_idle_shell_draws_no_frame_as_ten_seconds_pass` checks
  the same over ten seconds of fake time.

## Known limitation (not fixed in M4-11)
The thread's GPU is created by whoever needs it first. If a headless render (the inspector's `screenshot`) creates it
before the first Wayland present, the Wayland surface may not be creatable on that GPU, and the present fails with E0028.

## Amendment (2026-12-21)
The first frame the GPU cannot draw ends the run (E0028/E0029/E0030, exit 1); before, the bar stayed open without frames and without a message. The shell checks `render_error` after each render pass (`Shell::run`), and an empty surface after scaling is E0029 instead of a panic.
