# 0065: run-time libraries

Date: 2026-12-21 · Status: proposed (decided by Claude, for review). Implements the follow-up of M4 on #87.

## Context
The user ran `kachel run examples/bar` on niri, outside the devshell, and got `error[E0016]: there is no Wayland display:
The wayland library could not be loaded`. A display existed. wayland-sys (feature `dlopen`, enabled by wgpu-hal) could
not dlopen `libwayland-client.so`, because nothing on the path named where libwayland lives. The same holds for
`libvulkan.so.1`, which wgpu dlopens for every frame. NixOS has no global library path, and the devshell provides these
libraries only through its `LD_LIBRARY_PATH`. The message blamed the display, so the user looked in the wrong place.

## Decision
1. A run-time library that cannot be loaded is E0030 "a run-time library cannot be loaded". kachel checks the Vulkan
   loader before it creates the wgpu instance (`Gpu::new`, through `libloading`), and wayland-client's `NoWaylandLib`
   becomes E0030 when the bars connect to the display. A display that does not exist stays E0016. The message names the
   library and the two ways out: run inside `nix develop`, or use the `kachel` package.
2. The flake has a `kachel` package (`nix build .#kachel`, also `packages.default`). It is built with the pinned
   toolchain of the devshell, and patchelf puts the devshell's run-time library directories on the binary's run path.
3. No `LD_LIBRARY_PATH` wrapper around the binary: it would leak into every process the shell spawns. The devshell keeps `LD_LIBRARY_PATH`, so that `cargo run` and the tests find the
   libraries.

## Consequences
- A bar started from niri's `spawn-at-startup` uses the package's binary (`result/bin/kachel run DIR`, or the store
  path). A binary from `cargo build` needs the devshell; outside it, the run stops with E0030, and its explain text
  says so.
- The package is a release build of `kachel-cli`; its tests do not run in the package (they need lavapipe and sway,
  which the devshell provides).
- The run path is fixed to the store paths of the pinned nixpkgs. Updating the flake lock updates the libraries.
- Goldens: `render/vulkan_missing` and `run/wayland_missing` (both hide the system libraries with
  `LD_LIBRARY_PATH=/nonexistent`; the Wayland case sets `WAYLAND_SOCKET=0`, because wayland-client checks the socket
  path before the library), and `explain/e0030`.

## Amendment (2026-12-22, accepted, decided by the user): the package is built with crane
`buildRustPackage` compiled every dependency again after each change. The `kachel` package is now built with crane (a new flake
input): the dependencies are a derivation of their own (`kachel-deps`), which is kept until Cargo.lock, a Cargo.toml or the
toolchain changes. The toolchain, the sources, the run path and the skipped tests stay as in point 2.
