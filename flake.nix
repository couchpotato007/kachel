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
          ];
          # Build output goes to disk, not the RAM-backed /tmp; 2 cores, so 2 jobs.
          CARGO_BUILD_JOBS = "2";
          shellHook = ''
            export CARGO_TARGET_DIR="$HOME/.cache/kachel-target"
          '';
        };
      });
    };
}
