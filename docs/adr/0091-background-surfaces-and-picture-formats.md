# 0091: Background surfaces, JPEG and WebP

Date: 2026-12-24 · Status: accepted (decided by the user in the M10 grilling session). The points under "Details" were
proposed by Claude and accepted by the user on 2026-12-24. Amends ADR 0079 (picture formats).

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

## Details (proposed by Claude, accepted by the user)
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

## Built (#223)
- A computed picture is read when a frame has said how large it is shown (`ToProgram::Pictures`). It is kept as the
  smallest mip level that covers the box in device pixels, a box counting as at least 256 x 256: a 2048 x 1024 JPEG in a
  60 x 30 box is kept at 512 x 256, and in a 600 x 300 box at 1024 x 512. A larger box reads it again; the old picture
  stays ready until the new is taken.
- A mip level, not a resize: the drawn pixels are the same, a kept picture equals the whole picture's level pixel by
  pixel.
- Slices and fixed pictures are kept whole. Up to 4 pictures are decoded at a time, and results come in the order they
  were asked for.
- The scene has `decoded` beside `size` (the file), only when the picture is kept smaller.
- A file that changes while it is read is read again after that; what the first read found is shown until then. One path is
  never read twice at a time.
- Measured with 30 photos of 3840 x 2160 in boxes of 240 x 135 (release, headless, 2 cores): the peak memory is 135 MB
  instead of 1292 MB, and all are ready after 2.3 s instead of 4.6 s.

## Built (#224)
- A `starting` glide waits while the element's own `paint` holds a `loading` picture: it shows its `starting` values,
  and the scene has `waits_for_picture`. Only a first sight waits, so a picture that changes later starts no glide.
- Under Reduce Motion a waiting element that moves in shows opacity 0 at its place, then fades in once the wait is over.
- `wait` does not answer while such a picture loads (E0035 on its timeout).

## Built (#225)
- `shell.background` opens the surface on the layer Background with the namespace `kachel-background`, covering its output,
  in the manner of a bar. Its nodes, pointer, snapshot and `record` work, and it is named `background-OUTPUT` in the tree.
- A second background of an output gives W0020, and an unknown output W0007 names `shell.background`.
- Bars now follow a changed size and scale of their output too, and so does a background. A bar on Wayland is no longer drawn
  on opaque black: what it does not paint, or paints translucent, shows what is behind it (a bar without a `paint` was black).

## Built (#229)
- The gap: a program could not know when a picture can be drawn, so picture and colors could not change together. Closed
  generally with the prop `on_load = fn(r: Result[(), string]) -> ()` of every element: called before the frame that shows
  the pictures of the element's own `paint`, again only when the paths or the outcome change. A handler may show another
  picture that is there already; a frame looks at most 16 times.
- The picker is Kachel code: `examples/bar/picker.kl` (panel) and `examples/bar/wallpaper` (package). A choice puts a layer
  with opacity 0 on top and asks for its colors; when both are there, one handler shows the layer and gives the theme
  its scheme. Older choices are dropped by their number. A picture that fails changes nothing and is named in the panel.
  Changed in #256: the picker is a window of its own (`shell.window`, title "Wallpaper", app id `kachel.wallpaper`),
  not a panel; the `wallpaper` button of every bar toggles it, and the note is named in the window.
- `wallpaper.enabled = false` opens no background; a choice then changes the colors only.
- A placed child of a `Box` cannot fill it, so the background takes its size from `niri.outputs`.

## Measured in #231
Release binary, `examples/bar`, a headless sway with lavapipe, outputs of 3840 x 2160, 2 cores; two runs each, which differ by less
than 1 MB. lavapipe keeps the GPU's memory in the process, so a real GPU shows less here and the rest as GPU memory.
`scripts/background-cost.sh BINARY PICTURE_A PICTURE_B` measures the same on a real niri; the
user's numbers are below.

| VmRSS / Pss in MB | without a picture | with a 4K JPEG | difference |
|---|---|---|---|
| one output | 132 / 114 | 260 / 226 | +128 / +112 |
| two outputs | 165 / 131 | 325 / 259 | +160 / +128 |

- With one output the picture is held twice: 32 MB decoded pixels on the program's side and 43 MB as a texture with its mip levels.
  The other large part is a buffer of the output (32 MB). A second output adds its buffers and not a second copy of the picture.
- Found here: wgpu took memory in blocks of 64 to 256 MB and kept the buffer that had uploaded the picture for good. The device now
  asks for small blocks (`MemoryHints::MemoryUsage`): 32 MB less with a picture, unchanged without one.
- Idle CPU: 0.0 to 0.5 % with a picture, 0.0 to 0.1 % without.
- During ten changes in a row (pictures and light/dark fade together) lavapipe uses both cores (189 %), because it paints every pixel of a 4K
  output on the CPU. This says nothing about a real GPU.
- The stripped release binary grows from 33,137,032 bytes (`main`, the end of M9) to 34,326,712 bytes (+1.19 MB, +3.6 %).
- Reload of `examples/bar` (JIT, headless, five edits each): 137 to 175 ms for an edit within a line of `bar.kl`, 146 to 152 ms for one of
  `theme.kl`; with the example of `main` 52 to 77 ms. An edit that inserts a line at the top of a file takes 180 to 221 ms (`main`: 64 to 116 ms),
  since every function of the file is compiled again.

On the user's niri with a real GPU (2026-12-24, three runs each, which differ by less than 1 MB; accepted by the user):

| | without a picture | with a picture | difference |
|---|---|---|---|
| VmRSS / Pss in MB | 61 / 55 | 106 / 100 | +44 / +44 |
| GPU memory reported by the driver in MB | 131 | 183 | +52 |
| CPU idle | 0.0 % | 0.0 % | |
| CPU during ten changes in a row | | 17 % | |

**Closed by ADR 0097 (#233):** the example missed the goal of ADR 0053 (a reload under 100 ms). It now takes 51 to 66 ms for an edit
within a line.
