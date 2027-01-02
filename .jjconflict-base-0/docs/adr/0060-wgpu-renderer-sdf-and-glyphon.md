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

## Implementation (M4-10)
- **Display list.** `Painter` records `DrawList` commands; `cpu::render` (tiny-skia) and `gpu::Gpu` draw the same list
  into a `Frame` (premultiplied RGBA8). `KACHEL_RENDERER` is `cpu` (default until M4-12) or `gpu`; an unknown value is
  E0024. Without an adapter the GPU path reports E0028 (exit 1, the wgpu reason in the message).
  M4-12: `cpu::render`, `KACHEL_RENDERER` and its E0024 are removed; the GPU is the only renderer.
- **Cross-check.** Every golden case with PNG artifacts runs again on lavapipe (`KACHEL_LAVAPIPE_ICD`). A pixel differs
  when a channel differs by more than 48; a case passes at most 1.0 % differing pixels. Stdout, stderr, exit code and
  the scene JSON must be identical. Each PNG case runs twice on the GPU: the bytes are identical in every case (lavapipe
  is byte-stable). M4-12: the cross-check against the CPU and the second GPU run against it are removed; each PNG case
  still runs twice and must write identical bytes. #256: where a case has an interpreter pass, that pass is the second
  run: it is compared with the same expected bytes.
- **Known differences.** Five cases exceed 1.0 %, for CPU-side causes (see the experiment below). They are listed in
  `tests/golden/gpu_known_differences.txt` with their measured share; a listed case passes up to that share plus 0.10
  points, and a listed case under 1.0 % is stale. The list is deleted in M4-12 (#99), when tiny-skia goes and the PNGs
  are re-blessed from the GPU. The CPU PNGs stay the expected ones until then.
  M4-12: the list is deleted and the PNGs are re-blessed from the GPU (45 files). The spike test
  (`crates/kachel-render/tests/spike.rs`) was removed with tiny-skia; its font check is a unit test in
  `crates/kachel-render/src/lib.rs`.
- **Experiment (CPU side, reverted).** Corners as cubic Béziers with kappa 0.5522847 instead of `quad_to`: `style_radius`
  goes from 1.40 % (max 224) to 0.00 % (max 34). The quadratic corner lies up to 0.06 r outside the circle, so the CPU
  corners are fuller than the GPU's circle (CSS). Rounding the text origins did not help: the text cases stay at
  1.33 / 2.19 / 2.20 / 2.20 % with the corners changed, and rounding the origins as well makes them worse (1.84 /
  3.31 / 3.42 / 3.42 %). Both paths disable hinting, so the text cause is still open.
- **Text baseline.** cosmic-text draws the CPU glyphs at the truncated line position, glyphon adds the rounded one. The
  GPU text area is shifted by the difference, which moved 22 cases from failing to 5.
- **Thread-local GPU.** The GPU lives in a `thread_local!` wrapped in `ManuallyDrop`: wgpu panics when its queue is
  dropped during thread-local destruction, so the process aborted at exit after a GPU render.
