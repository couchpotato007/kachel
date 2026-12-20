# 0060: The wgpu renderer: own SDF pipeline with glyphon

Date: 2026-12-20 · Status: proposed (decided by Claude, for review). Implements the spike of the ADR 0037 amendment
(ticket #88, M4-01).

## Context
ADR 0037 makes wgpu the only renderer from M4 on, headless on Mesa's lavapipe. Its amendment leaves open how wgpu draws:
(A) a small own pipeline, SDF quads for rounded rectangles and borders, with glyphon for text (keeps cosmic-text), or
(B) vello with parley. The criteria are build time and size, byte-identical output across runs on the pinned lavapipe,
idle memory, and text quality.

## Decision
1. **Variant A: an own wgpu pipeline with glyphon.** One instanced quad pipeline in WGSL. Each instance has a rectangle,
   a radius, a fill, a border width and color, and an opacity. The rounded rectangle is an SDF with 1 device pixel of
   antialiasing, blended with premultiplied alpha. Text goes through glyphon (cosmic-text 0.19, as in M2), with the
   bundled DejaVu Sans only.
2. **Goldens stay byte-identical.** Both variants gave identical PNG bytes across processes on lavapipe, at scale 1 and
   2. The 1 LSB fallback of the ADR 0037 amendment is not needed. PNG goldens compare exactly on the pinned lavapipe.
3. **Lavapipe in the devshell.** The flake adds `vulkan-loader` and `vulkan-tools`, puts `vulkan-loader`, `wayland` and
   `libxkbcommon` on `LD_LIBRARY_PATH` (wgpu dlopens them), and exports `KACHEL_LAVAPIPE_ICD`, the lavapipe ICD file
   of the pinned Mesa. `VK_ICD_FILENAMES` is not set globally, so a real GPU stays the default on niri. Headless
   rendering selects lavapipe with that file (the details belong to M4-10).
4. **Texture format** `Rgba8Unorm` for the offscreen target, as in the spike.

## Measurements
Spike code lived outside the repo in `/home/dev/.cache/kachel-spike/m4/` (raw numbers:
`/home/dev/.cache/kachel-m4-notes/88-results.md`). The scene is a 400x32 bar on #2e3440 with three rounded 28x24
buttons (radius 6; one with a 1px border, one at opacity 0.5), labels, and right-aligned "Kachel 12:34" in DejaVu Sans
14px. It is rendered offscreen at scale 1 and 2 and read back to PNG. Device: "llvmpipe (LLVM 21.1.8, 256 bits)".

| Metric | A: own SDF + glyphon | B: vello + parley |
|---|---|---|
| Versions | wgpu 30.0.2, glyphon 0.12.0, cosmic-text 0.19.0 | wgpu 30.0.2, vello 0.12.1, parley 0.14.0 |
| Clean release build, 2 jobs | 365 s | 184 s (343 s on the first build) |
| Crates compiled / in Cargo.lock | 114 / 174 | 124 / 185 |
| Stripped binary | 9.12 MB | 10.15 MB |
| Byte-identical across processes | yes (scale 1 and 2) | yes (scale 1 and 2) |
| VmRSS after one render, lavapipe | 56–58 MB | 256–257 MB |
| Text quality at scale 1 and 2 | clean; indistinguishable from B by eye | clean |

Build times are single runs, and B's two builds differed by almost 2×, so they do not separate the variants. The devshell
closure grows by 2.8 GB (Mesa 1.07 GB, LLVM 0.6 GB), the same for both variants.

## Why A
- **Memory decides.** B needs about 200 MB more resident memory for the same scene on the same driver: vello's compute
  pipelines and buffers. The idle budget is 40 MB (ADR 0037 amendment), and B is out of reach of it.
- A keeps cosmic-text, so the text code and the font setup of M2 (ADR 0018) carry over. During the cross-check against
  tiny-skia both renderers shape text the same way, so text differences come only from rasterization.
- The paint features of M4 are few (rectangles, rounded corners, borders, opacity, text), and the M5 ones (shadows,
  blur, gradients) are cheap as SDF terms or extra passes. A general vector renderer is not needed yet.
- Size, crate count and determinism are a tie or favour A slightly.

## Consequences
- `kachel-render` gains `wgpu` 30 and `glyphon` 0.12 in M4-10. glyphon turns on cosmic-text's default features, so
  `fontconfig-parser` (pure Rust) is compiled. No system font is loaded: the font database stays empty except for
  DejaVu Sans, and the M2 test of that remains. This relaxes ADR 0018 point 5 ("fontconfig feature off").
- **Open: idle memory on real niri.** Headless on lavapipe, A is at 56–58 MB, above the 40 MB budget, but lavapipe
  carries LLVM and its JIT. The budget is about a real GPU on niri. It is measured in M4-11 with the real bar. If it
  fails there, M4-11 reports the numbers and the budget comes back to the user. Releasing the device after a headless
  render, and limits (`wgpu::Limits::downlevel_defaults`), are the first things to try.
- If A turns out too limited in a later milestone (paths, complex vector art), vello can be revisited. The scene JSON
  and the goldens do not depend on that choice.
