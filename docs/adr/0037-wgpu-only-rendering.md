# 0037: GPU rendering with wgpu only, headless on lavapipe

Date: 2026-12-19 · Status: accepted (decided by the user); implemented in M4. Supersedes ADR 0018 from M4 on.

## Context
M2 renders on the CPU with tiny-skia (ADR 0018), headless and on niri with the same code, and its PNG goldens are
byte-identical. Animations and panels need the GPU. Keeping a software renderer beside a GPU renderer means two paint
paths to maintain. GPU output is not byte-identical across drivers, and the development container has no GPU.

## Decision
1. **One renderer: wgpu.** tiny-skia is removed when the wgpu renderer lands (M4). There is no second software
   rasterizer to maintain.
2. **Headless on lavapipe.** Headless rendering (`kachel render`, `kachel run --headless`, screenshots) draws into an
   offscreen texture and reads it back. Without a GPU, wgpu uses Mesa's lavapipe (Vulkan on the CPU), pinned in the
   flake; it is also the fallback on machines without a usable GPU.
3. **Goldens.** PNG goldens are byte-identical on the pinned lavapipe only; on other adapters screenshots are for
   viewing, not for exact comparison. The scene JSON does not depend on the renderer and stays the exact assertion
   (ADR 0038).

## Alternatives
- vello on the GPU with vello_cpu headless: one scene, two rasterizers, close but not byte-identical.
- tiny-skia kept as headless and fallback renderer: two paint paths.

## Consequences
- The devshell gains Mesa with lavapipe (larger download and build).
- All PNG goldens are re-blessed once, together with the style migration of ADR 0033 (same milestone).
