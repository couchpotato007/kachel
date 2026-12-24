# 0091: Background surfaces, JPEG and WebP

Date: 2026-12-24 · Status: accepted (decided by the user in the M10 grilling session). The points under "Details" are proposed
(decided by Claude, for review). Amends ADR 0079 (picture formats).

## Context
Bars and panels sit on the layer `Top`; the shell cannot draw behind the windows. Wallpapers are mostly JPEG or WebP, and
`Image` reads PNG and SVG.

## Decision
1. **`shell.background`** opens a surface behind all windows of an output, with any element as its root, in the manner of `shell.bar`.
   It is not a wallpaper command: pictures, shaders and later widgets go there alike.
2. **Another program may show the wallpaper instead.** Nothing else in M10 depends on this surface.
3. **Each output may show its own content**, since the root is ordinary code.
4. **`Image` reads JPEG and WebP** wherever it reads PNG. No AVIF, no JPEG XL, no animated pictures.
5. **The change of a picture is program code**, made of `starting`, `exiting`, `~` and `effect`. If that is not enough, those are improved.
6. **Video is not part of M10** (SPEC 14). A `Video` element could later be used on the same surface.

## Details (proposed by Claude, for review)
- The surface is on the layer `Background`, covers the whole output, also below bars, reserves nothing and takes no keyboard. Its
  namespace is `kachel-background`, so that a niri layer rule can address it (for example `place-within-backdrop`).
- A `starting` glide of an element whose own `paint` holds a picture that is `loading` begins when the picture is `ready` or `failed`.
  Otherwise a fade would run while there is nothing to see.
- The orientation in the EXIF data of a JPEG is applied. A picture is taken as sRGB; embedded color profiles are ignored.
- A picture much larger than its element is scaled down when it is decoded, so that thumbnails of large photos stay cheap.
- An idle background draws nothing. Its memory is measured for one and two outputs and recorded here.
