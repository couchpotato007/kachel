# 0002: Compiler and runtime in Rust, toolchain via a Nix flake

Date: 2026-12-19 · Status: accepted (decided by the user)

## Context
Most of the work is system integration, not the language: Noctalia depends on about 30 libraries. OCaml would suit the
compiler but has almost nothing for Wayland, D-Bus or GPU rendering; Zig or C++ would mean much more manual work and no
Cranelift.

## Decision
1. Compiler, interpreter, runtime and built-in services are one Rust cargo workspace (crates `kachel-*`, one binary
   `kachel`). Rust provides Cranelift, smithay-client-toolkit, zbus, niri-ipc, taffy, parley/cosmic-text,
   tiny-skia/vello and wgpu.
2. The parser is hand-written recursive descent with error recovery; tokens including comments are kept for a later
   formatter.
3. The toolchain comes only from a Nix flake, which sets a disk-based `CARGO_TARGET_DIR` and limits build jobs (the
   container has 2 cores, 4 GB RAM and `/tmp` in RAM).

## Consequences
- Slow builds on a small machine; one cargo process at a time.
