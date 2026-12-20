{
  description = "Kachel development shell";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { self, nixpkgs, rust-overlay }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system:
        f (import nixpkgs {
          inherit system;
          overlays = [ rust-overlay.overlays.default ];
        }));
    in
    {
      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          packages = [
            (pkgs.rust-bin.stable.latest.default.override {
              extensions = [ "rustfmt" "clippy" ];
            })
            # Headless Wayland compositor and screenshot tool for the integration test of the Wayland backend (ADR 0032).
            pkgs.sway
            pkgs.grim
            # Profiler for the JIT (ADR 0057, 83-A): `perf record` / `perf report` on `kachel run`.
            pkgs.perf
            # Vulkan loader and tools for the wgpu renderer (ADR 0037); vulkaninfo checks the ICD below.
            pkgs.vulkan-loader
            pkgs.vulkan-tools
          ];
          # wgpu dlopens libvulkan and libwayland at run time.
          LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath [ pkgs.vulkan-loader pkgs.wayland pkgs.libxkbcommon ];
          # Mesa's lavapipe, pinned by flake.lock, for headless wgpu (ADR 0037). Do NOT set VK_ICD_FILENAMES
          # globally: the real GPU driver must stay the default; headless callers set it to this value.
          KACHEL_LAVAPIPE_ICD = "${pkgs.mesa}/share/vulkan/icd.d/lvp_icd.${pkgs.stdenv.hostPlatform.uname.processor}.json";
          # Build output goes to disk, not the RAM-backed /tmp; 2 cores, so 2 jobs.
          CARGO_BUILD_JOBS = "2";
          shellHook = ''
            export CARGO_TARGET_DIR="$HOME/.cache/kachel-target"
          '';
        };
      });
    };
}
