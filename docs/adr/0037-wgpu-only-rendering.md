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

## Amendment (2026-12-20, decided by the user in the M4 grilling session)
- **tiny-skia during the switch.** tiny-skia stays until the wgpu renderer is complete, as a check of the port: a test
  renders every PNG golden on both renderers and compares them within a tolerance. At the end of M4 tiny-skia is removed
  as decided above; it is not kept as a permanent pixel oracle, because every later paint feature (shadows, gradients,
  blur, motion) would have to be written twice, and SDF and path antialiasing differ by more than a strict tolerance.
- **How wgpu draws** is decided by a spike at the start of M4 (as ADR 0018 did in M2): (A) a small own pipeline (SDF
  quads for rounded rectangles and borders) with glyphon for text (keeps cosmic-text), the favourite, against (B) vello.
  Criteria: build time and size in the devshell, byte-identical output across runs on the pinned lavapipe, idle memory
  on real niri, text quality. The result is a new ADR.
- **Determinism fallback.** If the spike shows that lavapipe is not byte-identical across runs, PNG goldens compare with
  at most 1 LSB difference per channel, recorded as a further amendment.
- **Idle budget.** Idle VmRSS of the sample bar under 40 MB on real niri with a GPU, 0.0 % CPU when idle, and no frame
  drawn without a change (measured with `scripts/idle-memory.sh`).

### Done in M4-12 (#99)
- tiny-skia is removed: one paint path, the GPU. The Wayland backend presents only through `wgpu` surfaces, and the PNG
  encoder is the `png` crate. The PNG goldens are re-blessed once from wgpu on lavapipe: 45 files, all other golden
  output unchanged.
