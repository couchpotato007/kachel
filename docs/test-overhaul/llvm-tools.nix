# llvm-profdata and llvm-cov of the pinned toolchain, for coverage.sh only.
let
  flake = builtins.getFlake (toString ../..);
  pkgs = import flake.inputs.nixpkgs {
    system = builtins.currentSystem;
    overlays = [ flake.inputs.rust-overlay.overlays.default ];
  };
in pkgs.rust-bin.stable.latest.llvm-tools or pkgs.rust-bin.stable.latest.llvm-tools-preview
