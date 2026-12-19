# 0018: Rendering libraries for M2

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-19) · Superseded by ADR 0037 from M4 on (GPU rendering with wgpu only).

## Context
SPEC section 10.5 renders M2 on the CPU into `wl_shm` buffers, with the same rasterizer that `kachel render` uses
headless, and with bundled fonts so that headless output is identical on every machine. The spike (ticket #17, M2-01)
chooses the rasterizer (tiny-skia or vello_cpu), the text library (parley or cosmic-text) and the layout library
(taffy) by measurement. Criteria: headless determinism, build time and size in the devshell, text quality, and fit
with `wl_shm` buffers.

## Decision
1. **Rasterizer: tiny-skia 0.12.** Pixmaps hold premultiplied RGBA8, which matches the ARGB8888 buffers of `wl_shm`
   after a byte swap (point 6). It encodes PNG itself (`Pixmap::encode_png`).
2. **Text: cosmic-text 0.19.** It shapes the text and rasterizes glyphs through its `SwashCache`; the glyph coverage
   is drawn with tiny-skia. parley 0.14 with vello_cpu also works (measured below), but it builds 17 crates more and
   needs its system-font feature turned off to build in the devshell without fontconfig. Its advantage (vello_cpu
   and GPU paths later) can be revisited when animations need it.
3. **Layout: taffy 0.17.** It lays out a fixed root box with one child text box; the text is placed in the child's
   content box. Only the spike uses it so far.
4. **Fonts: one bundled face, nothing else.** The font is DejaVu Sans 2.37, embedded with `include_bytes!` in
   `kachel-render` (`fonts/DejaVuSans.ttf`, licence in `fonts/LICENSE`). The `fontdb` database is created empty and
   gets only that face. `FontSystem::new()` and every system font call are forbidden in headless code; a test checks
   that the database holds exactly one face named "DejaVu Sans".
5. **Determinism.** Hinting is off (`Attrs::cache_key_flags(CacheKeyFlags::DISABLE_HINTING)`). The locale is fixed to
   `en-US`. Layout uses taffy's f32 arithmetic on fixed sizes. cosmic-text's default features are off, so the
   `fontconfig` feature is not compiled and no system font code is reachable. The PNG has no metadata chunks that vary.
   The golden test (`crates/kachel-render/tests/spike.rs`) and a determinism test render twice and compare bytes.
6. **`wl_shm` fit.** `wl_shm` ARGB8888 is one little-endian 32-bit word per pixel, so in memory the bytes are B, G, R,
   A. Compositors expect premultiplied alpha, which tiny-skia already produces. The conversion is therefore a swap of
   the red and blue bytes, done in place: `kachel_render::rgba_to_argb8888_in_place`, with a unit test. A later
   buffer can be drawn straight into a `wl_shm` mapping with no second copy, if the pixmap is created over that
   memory (tiny-skia `PixmapMut`).

## Measurements
Spike code lived outside the repo in `/home/dev/.cache/kachel-spike/` (one binary crate per variant, own target
directory, one build at a time, inside the devshell). Each draws a 200x40 white box with "Kachel 12:34" in DejaVu Sans.
Build times are clean `cargo build --release` runs with 2 jobs. Compile counts are the `Compiling` lines of that
build, including the spike crate. Sizes are of the stripped release binary.

| Metric | A: tiny-skia 0.12 + cosmic-text 0.19 + taffy 0.17 | B: vello_cpu 0.5 + parley 0.14 + taffy 0.17 |
|---|---|---|
| Clean release build | 109 s | 112 s |
| Crates compiled | 66 | 83 |
| Stripped binary | 4.20 MB | 5.30 MB |
| Two runs byte-identical (sha256 of PNG) | yes | yes |
| Text quality (viewed at 1:1) | clean, even spacing, hinting on | clean, very similar; hinting not controlled |
| System font feature | cosmic-text default `fontconfig` feature must be off, else it is compiled in | parley default `system` feature needs fontconfig; the build failed without `default-features = false` |
| Buffer fit | premultiplied RGBA8 pixmap, direct swap to ARGB8888 | premultiplied RGBA8 pixmap, same swap |

The shipped crate turns hinting off, so its golden PNG is not byte-equal to the spike A output (both are legible).
Variant B's stripped size was measured on the final spike source. Its build time was measured before the glyph
position fix, which changes no dependency.

## Consequences
- New crate `crates/kachel-render` (workspace member) with `tiny-skia`, `cosmic-text`, `taffy`, `fontdb`. The
  flake is unchanged: no system library is needed in the devshell.
- `Cargo.lock` gains `fontconfig-parser`, a pure-Rust XML reader that `fontdb` depends on unconditionally. No
  system library is linked and no system font is loaded.
- The golden PNG is blessed with `UPDATE_GOLDEN=1 cargo test -p kachel-render`, the same variable as the CLI
  golden tests in `kachel-cli`. A separate variable would not match the existing mechanism.
- Cross-machine identity is assumed from the fixed font, hinting off and fixed locale; it is verified only across runs
  on one machine so far.

## Open
- Verify the golden on a second machine (ticket M2 CI or a second devshell).
- Revisit parley and vello_cpu when GPU rendering or text editing needs more than shaping.
