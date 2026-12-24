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

## Built (#222)
- Decoders: `zune-jpeg` (pinned to 0.5.15) and `image-webp` (0.2.5), both pure Rust. The format is found by the content:
  a JPEG by its start marker, a WebP by its RIFF header.
- Small damage in a JPEG is passed over, as browsers do; a file cut short is broken (JPEG: "the file is cut short").
  A panic of a decoder is caught and is a reason of the broken image.
- CMYK JPEGs are decoded as RGB, because zune-jpeg 0.5.15 writes wrong pixels for CMYK to RGBA.
- An animated WebP is refused. A side is at most 16384 pixels.
- The stripped release binary grows by 0.45 MB (33.35 MB to 33.79 MB).
