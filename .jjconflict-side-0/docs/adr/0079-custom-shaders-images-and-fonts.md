# 0079: Custom shaders, images and fonts

Date: 2026-12-22 · Status: accepted (decided by the user in the M6 grilling session). To be implemented in M7 (#151). The
points under "Details" are proposed (decided by Claude, for review), except where #151 is named.

## Context
The user wants no limits to the look of a shell: with shader support a user can draw anything. A look such as Windows XP also
needs images and its own fonts; Kachel has no images and only the bundled DejaVu Sans.

## Decision
1. **Shaders are WGSL files** of the project, checked when the program is checked, with errors as ordinary diagnostics, and hot
   reloaded.
2. **As a paint:** `Shader("gloss.wgsl", {strength = 0.5})` fills the element's box like any other paint of the stack.
3. **As an effect:** the property `effect = Shader("dissolve.wgsl", {amount = 0.3})` changes the painted content of an element
   and its children. Only an element with `effect` pays for the extra pass.
4. **A shader that reads the time** keeps its surface drawing, but only while it is visible.
5. **Images:** `Image("start.png", {slice = 6px})` is a paint; PNG and SVG, stretched as nine slices with `slice`.
6. **Fonts:** `font = "Name"` is looked up in the project first and then among the system fonts. Headless only the project's
   and the bundled fonts count, so that pictures are the same everywhere. A missing font is a warning, and the bundled one is
   used.
7. **Unused features cost nothing:** pipelines, decoders and font files are loaded at first use.
8. **Shaders written in Kachel come later.** The compiler would translate a subset of the language to WGSL, with the same types
   and diagnostics. The call `Shader(...)` is designed so that they fit without a change of syntax. *Decided for M8: ADR 0083.*
9. **Glass comes later.** A client cannot read what is behind its surface without help from the compositor.

## Details of shaders (M7, proposed)
- **The call.** `Shader(PATH)`, `Shader(PATH, PARAMS)`, in `effect` also `Shader(PATH, PARAMS, {margin = 12px})`. PATH is a string
  literal without interpolation, relative to the project root as imports are; PARAMS is a record literal. `Shader` and `Image`
  are written directly as calls, not passed around as functions. The value is an ordinary `Paint`, so a function can return it.
- **The file** has one of two functions, whose name says what it is for, and a struct `Params` if it takes parameters:

```wgsl
struct Params { strength: f32, tint: vec4f }

fn paint(in: Input, p: Params) -> vec4f {
  let gloss = p.strength * (1.0 - in.pos.y / in.size.y);
  return p.tint * gloss;
}
```

- An effect is `fn effect(in: Input, p: Params) -> vec4f` and reads the painted content with `content(pos: vec2f) -> vec4f`, which is
  transparent outside what was painted. Without parameters both take only `in`. Helper functions, constants and further structs
  are allowed; bindings, entry points and the names `Input`, `content` and `kachel_*` are not.
- **`Input`:** `pos` and `size` in logical pixels, from the top left corner of the element's box; `scale`, device pixels per logical pixel;
  `time` in seconds; `pointer` in the coordinates of `pos`, and (-10000, -10000) while the pointer is not on the surface.
- **Colors are premultiplied** everywhere in a shader: the color parameters it gets, what `content` returns and what the function
  returns. So `color * 0.5` fades, `mix` and a blur are right, and a glow can add light. Values are sRGB encoded, as in the
  rest of the renderer (ADR 0060).
- **Parameters.** Every field of `Params` is in the record and the other way round. A `f32` takes a `float` or a `Length` (in logical
  pixels), an `i32` an `int`, a `u32` a `bool` (0 or 1), a `vec4f` a `Color`; other types are refused. A value whose type
  is still open becomes a `float` for `f32`. Kachel takes the offsets from the compiled struct, so no padding is written by hand.
- **Gliding.** `~` is allowed at a `float`, `Length` or `Color` of the record: `{strength = s ~ Smooth}`. Its path in `animations` is
  `paint[0].strength`, or `effect.amount`. Two shaders of the same file have the same shape, so a stack glides between them;
  an `int` and a `bool` jump.
- **Time** counts from the opening of the surface and starts again at 0 after 4096 s, because a `f32` loses its precision. It is fake time when
  headless and 0 under Reduce Motion (#151). A shader reads the time when its code accesses `in.time`; only then its surface keeps
  drawing. In the same way only a shader that accesses `in.pointer` is drawn again when the pointer moves.
- **`is_idle`** (`wait`, `settle`) does not count a shader that reads the time (#151).
- **Checking.** `naga`, the shader compiler inside wgpu, checks the file; it moves into a crate `kachel-shader` that the checker and the
  renderer share. Kachel's own declarations are put behind the user's text, so that lines stay as they are.
- **Hot reload.** The watcher follows every `.wgsl` file of the project, named by a program or not (#173). A change of one
  is a reload, and an error keeps the running version, as an error in a `.kl` file does (ADR 0034). Which other files
  cause a reload or a new picture is listed in `docs/guides/tools.md`, "Hot reload".

- **Choices of the first implementation (M7-06, decided by Claude, for review).** An unsupported type in `Params` is
  E0340 at the field. `Params` is the second argument; `fn paint(in: Input)` alone is the form without parameters, and a
  record field given to it is E0338. A shader file is read once per analysis, and its error (E0337, E0340) is reported
  once, in that file. A path that is absolute or leaves the project root with `..` is not read: E0336 at the call.
  Imports accept `..`; `Shader` does not. The drawing (M7-06): a shader is one paint step with its own pipeline per file
  and texture format, made at first use and dropped after 256 frames unused. Its uniform holds the box in device pixels,
  the radius, the opacity, the scale and the surface size; its parameters are a second uniform (binding 1), absent
  without parameters. A parameter block is padded to 16 bytes. A shader paint in a layer is drawn as it is drawn
  directly. Choices of #172 (decided by Claude, for review): a `~` on a float, Length or Color member glides, found by the
  member's name (`paint[K].NAME`); an int or a bool keeps E0327. Under Reduce Motion a stack of shader paints glides
  (its floats and colours), and its lengths jump; other stacks cross-fade as before (#124). `in.time` and `in.pointer`
  are given to a shader that reads them only, and 0 to the others. The time counts from the first frame of the surface's
  tree. A surface keeps drawing for a time shader while visible; `settle` does not wait for it, and ends with a frame drawn
  at the time of the clock.
- Choices of #173 (decided by Claude, for review): a `.wgsl` file of the project counts as a `.kl` file for the watch:
  any change starts the same debounce and the same check, with no skip for a file that no program names (a `.kl` file
  saved without a change makes a generation too, so the same holds). A faulty or deleted shader file is a failed check
  with the diagnostic of its code (E0337, E0340 in the file; E0336, E0338 at the call), and the old generation keeps its
  compiled shader. A shader paint of a changed file jumps to the new version: the new generation is a new tree, so no
  transition starts; the time goes on as before.

## Details of effects (M7, proposed)
- `effect` is a property of every element that is not a surface, and takes a `Shader(...)` written directly. It is allowed in the
  modifier blocks. Between two effects of the same file the parameters glide; another file is switched at once.
- The effect gets the element with its children, painted at its painted size in device pixels, so `scale` and `translate_*` stay sharp. The
  opacity of the element applies to the result. `radius` does not clip it.
- It is clipped to the element's box (#151); `margin` adds room on all sides. `in.pos` still starts at the box, so it is negative in the
  margin. A shadow of the element itself lies outside its box and needs `margin` too. `margin` does not glide.
  *Changed in #174, see below: the effect is drawn over the box and its margin, not clipped to the box.*
- Texts and boxes inside are hit where the layout has them, whatever the shader does with the picture (#151).
- **Chosen in #174** (decided by Claude, for review):
  - The effect is a `Command::Effect`: its content is recorded between `begin_effect` and `end_effect` as a layer of its own, over
    the box and its margin, cut to the enclosing list grown by the margin (the part that can be seen plus what the shader can
    reach). An element with an empty box records nothing. Effects nest: the inner layer is drawn first.
  - The effect pass draws the box and its margin with the file (kind `effect`, bindings 2 to 4 for `content`); the result is
    multiplied by the opacity and blended over, with no radius clip. Its pipeline is kept per file and texture format.
  - A content layer is kept while its content is equal to the one at the same position of the last frame, so a parameter that
    glides draws the content once; its texture is freed with the layer, as for a panel.
  - A node with an effect paints its box, text and children inside it at opacity 1; the product of the opacities goes to the
    effect. A popup or a panel below it is not part of it.

## Details of images (M7, proposed)
- **The call.** `Image(PATH)` or `Image(PATH, {slice = 6px, fit = Contain})`, an options record with defaults as `Shadow` has:
  `slice = 0px`, `fit = Stretch`. An image is drawn in the box with its `radius`.
- **`Fit`** is a prelude enum `Stretch`, `Contain`, `Cover`. `Stretch` is also a variant of `Align`; as the value of `fit`, also in the
  branches of an `if` or `match` there, a variant is looked up in `Fit` first. Elsewhere `Stretch` stays the one of `Align`.
- **`slice`** is a length in the picture, where one pixel of a PNG is 1px. The corners keep this size on screen, the edges stretch along
  one axis and the middle along both. With `slice` over 0px, `fit` has no effect. A slice over half of the picture or of the box is
  reduced to that half.
- **Paths.** A string literal without interpolation is relative to the project root and is checked. Any other string is a path at run time,
  absolute or relative to the project root. The format is found from the content, not the name.
- **Scaling** is linear with mipmaps, on premultiplied colors. A picture over the size limit of the GPU counts as broken.
- **State** in the scene: `loading`, `ready` or `failed`. A fixed image is decoded at its first use and is there in the first
  frame that shows it. A computed image is decoded on a worker thread, one at a time; on a fake clock the step waits for it, so that
  headless runs stay deterministic. `loading` is seen headless only in the frame that asks for the image.
- An image that no surface shows is freed with the next frame. A failed one is warned about once per path, until the file changes.
- **SVG** is rasterised at the shown size in device pixels. While the size glides, the last raster is stretched, and it is made
  again when the size rests, or when the shown side is over twice the raster's. The rasteriser is chosen in M7-11 (#176).
- **Chosen in #175** (decided by Claude, for review):
  - The decoder is the crate `kachel-image`, shared by the checker and the renderer. `decode` gives a `Picture` of premultiplied
    RGBA8 with a hash of its pixels; a PNG or an SVG is read, and anything else is "not a PNG or SVG image". A fixed path is decoded by the
    checker and the same picture is drawn, so what is checked is what is shown. A computed path is read by the loader `Images`,
    the one type that #177 changes.
  - The call takes `Image(PATH)` alone or with its options record; the options are `slice` and `fit`, and `fit` names the
    variants of `Fit`. A `Stretch` in `fit` is looked up in `Fit` first (see above).
  - The geometry is one function of the box, the picture's size, `fit` and `slice`: without a slice one piece placed by `fit`,
    with a slice nine pieces. A slice is reduced per axis to half of the box and to half of the picture; the screen corner is
    in logical pixels and the source corner in picture pixels.
  - The drawing is one draw per piece. The sample of a piece is clamped to its own part of the picture, inset by half a texel of
    the mip level the hardware picks, so a slice border does not bleed at the level that is sampled. Mip levels are made on the
    CPU by averaging 2 x 2 premultiplied pixels, rounding the sides down; the texture is uploaded once per picture.
  - A picture's texture is kept per `Arc<Picture>` with a `Weak`, and freed by `free_layers` when no list holds the picture, as a
    layer's texture is. Two `Command::Image` are equal when their pictures have the same hash.
  - A picture over the device's texture size draws nothing and has no texture. The scene cannot know that size, so such a
    picture stays `ready` in the scene (an open doubt).
  - Two pictures of one path glide their `slice` in a stack, as a length of another paint does; another path cross-fades, and
    under Reduce Motion the slice jumps.

- **Chosen in #176** (decided by Claude, for review):
  - The rasteriser is `resvg` 0.51 with `default-features = false`: no text, no system fonts, no raster images, no
    gif, webp or other codecs. It is the crate `kachel-image`, so the checker and the renderer decode an SVG the same way.
    Its `<image>` elements are dropped: the resolver of `usvg` returns nothing for a data URL or a path, so an SVG reads no
    file and no network. An SVG with `<text>` shows no text (usvg has no font without the `text` feature).
  - Measured as the stripped release binary of `kachel` (`cargo build --release -p kachel-cli`, `strip`), on the same
    checkout with only the dependency changed:

    | Build | Stripped size | Growth | New packages in Cargo.lock |
    | --- | --- | --- | --- |
    | HEAD (#175) | 27,353,472 B | - | - |
    | `usvg` 0.51 + `tiny-skia` 0.12, own renderer (paths, solid and gradient paints, strokes, clip paths, group opacity; no filters, masks or patterns) | 28,327,888 B | +974,416 B (0.93 MiB) | 14 |
    | `resvg` 0.51, `default-features = false` | 28,644,680 B | +1,291,208 B (1.23 MiB) | 20 |
    | `resvg` 0.51, `default-features = false`, as shipped in #176 (with the raster code of the render side) | 28,667,464 B | +1,313,992 B (1.25 MiB) | 20 |

    The first two rows measure the rasteriser alone, a probe; the last row is the binary as shipped, and all are under
    the 2 MB limit. The own renderer is 316,792 B smaller with 6 packages fewer, but it would be a second SVG renderer
    with no masks, patterns or markers, and an SVG using them would draw wrong without a warning. `resvg` is the
    reference renderer of `usvg`'s tree, so it is chosen; the price is six packages and 0.3 MiB.

  - The file: `Source` is `Raster(Arc<Picture>)` or `Vector(Arc<Vector>)`. `decode` finds the format from the content: the PNG
    signature, else text that starts with `<` after white space and a byte order mark is an SVG, and anything else is "not a
    PNG or SVG image". An SVG is parsed by `usvg` with a resolver that returns nothing, so an `<image>`
    reads no file and no data URL. A broken SVG is "broken SVG image" with the parser's reason, and E0336 at a fixed path,
    as a broken PNG is. `Vector::raster(width, height)` is the SVG stretched to that many pixels, premultiplied RGBA8.
  - The raster: its size in device pixels is the box times the device scale; with a `slice` it is the natural size times the
    device scale and the element's `scale` (a slice is a length of the element); for `Contain` it is the picture fitted, for
    `Cover` the picture before the cut. The raster is made on the render side, in the paint of the surface.
  - The keep: the surface keeps the rasters from frame to frame (`Rasters` of `RenderTree`), keyed by the element, the
    SVG (its address) and the index of that SVG's paint in the element, so two SVGs or one SVG with two fits keep apart. A box that differs from the last frame's is a glide: the raster is stretched while no shown side is
    over twice the raster's side (the sides of the drawn picture, not of the box). A box equal to the last frame's is at rest: its raster must have the wanted size, else
    it is made again. A stretched frame keeps the surface drawing, as a time shader does, so that the rest is drawn. A
    raster of an element that no frame shows is dropped at the end of the frame, so a picture that no list holds is freed.
  - The source of a slice is `slice * unit` picture pixels, where `slice` is scaled by the element: `unit` is 1 over that
    scale for a PNG, and for an SVG the pixels of its raster per pixel of its natural size, over that scale.
  - The largest side: no side of a raster is over 8192 px (`MAX_SIDE`). A bigger one is scaled down together with the
    other side by the same factor, so the picture is stretched to its box, as a smaller raster is.
  - Open: only a glide of `width` is tested (render side). The scene shows the natural size of an SVG as decimals, `24.0`.

## Details of fonts (M7, proposed)
- `font` is a text value of type `string`, inherited like `color`. The name is the family name in the file, compared without regard to
  case. `weight` picks the nearest face of the family by the rule of CSS; there is no synthetic bold.
- The directory is `fonts/` at the project root, without its subdirectories. It is read only when the program uses `font`.
- **System fonts** come from the directories of fontconfig's configuration, read without linking it. `KACHEL_FONT_DIRS`, a list
  separated by `:`, replaces them, and is then used headless too; this is how the tests give a fixed set.
- `check` warns about a literal name that neither the project nor the system has; a run warns once per name it does not find, so
  a computed name is covered. The warning offers similar names.
- **Fallback** for missing characters is chosen per run of missing characters, the first system font that has them, a color font for emoji.
  The render thread loads it; the frame that needs it first is drawn with it.
- `computed` shows `font`, the family that is really used, and `font_fallback`, the families that filled in, when there are any.

## Scene JSON (M7, proposed)
- `paint` entries: `{"Shader": {"file", "params": {...}, "state": "ready"}}` and `{"Image": {"file", "fit", "slice", "size": [w, h],
  "state"}}`, `size` being the picture's own size once it is known. A color is written as in the other paints.
- `effect` on the node: `{"file", "params", "margin", "state"}`.

## Diagnostics (M7, proposed)
One code per kind of mistake; the message names the file, the field or the option.

| Code | For |
|------|-----|
| E0336 | a file that `Shader` or `Image` names is missing or cannot be read, or an image at a fixed path is broken |
| E0337 | an error in a WGSL file, at its place in that file |
| E0338 | parameters: missing, unknown or of the wrong type |
| E0339 | the form of the call: a computed path, a record that is not a literal, `Shader` or `Image` not called directly |
| E0340 | a shader file of the wrong kind: no `paint` or `effect`, both, the wrong one for its use, a reserved name or a binding |
| W0017 | an image at a computed path is missing or broken |
| W0018 | an unknown font |
| W0019 | a file in `fonts/` that is not a font |

An unknown option of `Image` or `Shader` is E0332, as for `Shadow`.

## Alternatives
- Shaders in Kachel at once: a compiler part of its own before anybody can write the first shader.
- Only built-in effects: every new look would wait for Kachel.

## Consequences
- A shader with an endless loop can hang the GPU; validation does not catch this.
- PNG goldens of shaders are exact on the pinned lavapipe only, as all PNG goldens are.

## Chosen in #177 (M7-12, proposed)

Decided by Claude, for review.

- **Computed paths are read on a worker.** `Images::get` of a computed path answers `Loading` at once and asks the
  generic worker (`kachel-image` `Worker<T: Task>`: a queue of jobs and their results, one thread per program, started at
  the first job). A job that panics is a failed result and the thread goes on. Dropping the worker does not wait for a
  job in progress, so a read on a FIFO that nothing writes cannot hold up the exit of the process. The result is posted
  and the loop is woken.
- **The waits are blocking, not polled.** The side that asks counts its outstanding results: one more per request, one
  less per job dropped by `retain`, one less per result taken. It blocks on the channel only while the count is above 0.
- **The loop waits for the worker on a fake clock.** The runtime counts background jobs in flight (`background()`),
  `busy()` includes them, and the fake clock does not advance while a job is busy (ADR 0026). `Shell` waits for the
  pictures after each step and draws the frame before it serves the inspector. On a real clock the loop goes on
  meanwhile: a timer, a frame or a handler is not kept back by a held-up read (test
  `a_held_up_background_job_does_not_stop_the_timers`).
- **A held-up read keeps a fake-clock run waiting.** A FIFO that nothing writes holds the read, so `run --headless --fake
  time=FILE` does not end while it is open (the fake clock waits, as for a child process). On a real clock the same
  shell is kept by the open surfaces, not by the read.
- **Nodes that show a path are rebuilt with its state.** A result marks the elements that show the path fresh and damages
  their surface; no handler and no `derived` runs for it.
- **A picture no element shows is freed.** `settle` gives up the pictures of paths that no element shows, and walks the
  elements only when a tree changed (damage, or a surface opened or closed) since the last walk. A path shown again is
  read again.
- **W0017** is a warning on stderr, printed once per path and per change of its file (`kachel explain W0017`). A failed
  read or a picture over the device's texture size is `failed` and draws nothing. The texture size is read from the GPU
  (`max_texture_dimension_2d`) and reported to the program as `ToProgram::TextureLimit`; the headless backend never draws
  and reports 8192, so that golden runs do not depend on a GPU. This value is a decision for review.
- **A computed picture is read again when its file changes.** The directories of the shown computed paths are watched,
  inside the project and outside it (inotify, `close_write` and `moved_to`; a deletion is no read). The worker reads the
  file again, the old picture stays until the new one is ready (never `loading` in between), and a failure is warned
  about again. A path that failed because its file was missing is read when the file appears.
- **A fixed picture that changes is a reload,** as a shader file is (#173): a new check, a new generation, the states
  kept; a broken file keeps the running look and reports E0336.
- **A computed picture is kept over a generation.** The next generation takes the read and failed pictures of the last
  one, so a picture still shown is ready in its first frame without a read. A picture being read is not carried.
- **`--no-reload` turns off both:** the reload of the fixed pictures and the reread of the computed ones.
- **Mip levels are made on the worker** with the picture (`Picture.mips`, the levels below the picture only); the
  renderer uses them when present and makes them itself otherwise. `mip_levels` lives in `kachel-image`. A picture is
  equal to another of the same size and hash.
- **SVG rasters over 512 device pixels a side** are made in the frame when the frame must be complete (`kachel render`,
  every PNG, headless, every fake clock). On a display with a real clock they are made on a worker of the render side:
  the element draws its last raster stretched, or a raster scaled down to 512 px a side while there is none, until the
  new one is back. The render side takes the result at the next frame, without a wake of the loop.

## Chosen in #178 (M7-13, proposed)

Status: proposed (decided by Claude, for review)

- **A new crate `kachel-font`** reads the project's `fonts/` directory: every TTF and OTF file (case-insensitive extension,
  files only, sorted by file name) gives a `Face` with its family (name ID 16, else 1), weight, style and path. A file that
  is not a font is kept as `Broken` with its reason and is W0019, once. A missing `fonts/` is an empty catalogue.
- **Lookup**: `find` by family name, case-insensitive. `nearest(family, weight)` follows the CSS weight rule, and upright
  is taken before italic. `similar` gives at most three names for W0018, by the Damerau-style distance that
  `kachel-diag::similar_names` already used for the element names.
- **Checker**: `font` is a `Str` prop of `Text`, `Container`, `Popup` and `Panel` (`E0306` on the others, as for `weight`).
  A literal name with no face is W0018 at the literal; the checker lists those names in `Analysis.unknown_fonts`, so that
  the runtime does not warn about them again. A `fonts/` file that cannot be read is W0019 at the file, with the reason.
- **Style**: `font` is inherited like `color`. An empty string is the bundled font (DejaVu Sans). `computed.font` is the
  family really used, written only where the text has a font of its own or inherits one. Names are interned, so the
  computed values stay `Copy`; the leak is bounded by the number of distinct names of a program.
- **Render**: a face is read into the font system at the first text that uses it, and only that file.
  In the database it has a family name of its own, made from its path, so that a text gets exactly the chosen file, also
  when a project's family is called "DejaVu Sans" or has only an italic face. Its bytes are read into memory, not mapped:
  a mapped file that an editor writes over would end the shell. The measure and the shaping caches are keyed by the face. The face's own weight goes to the
  attributes, so no synthetic bold or italic is made.
- **Runtime**: a computed name that no face has is W0018 on stderr once per name, unless the checker warned about it.
- **Hot reload**: a font file of `fonts/` that is written, made or removed is a reload when the program uses `font`, as a
  shader file is. A new generation forgets the faces read from files, so that the next one reads them again.
- Not decided here: system fonts, fallback for missing glyphs and `.ttc` collections (M7-14, #179).

## Chosen in #179 (M7-14, proposed)

Status: proposed (decided by Claude, for review)

- **System fonts.** A name that the project's `fonts/` lacks is looked up among the system's fonts (`kachel-font`,
  `system.rs`). The directories are, in order: `KACHEL_FONT_DIRS` (separated by `:`, replacing all others, also headless);
  else the fontconfig file (`FONTCONFIG_FILE`, else `/etc/fonts/fonts.conf`), read without linking fontconfig: its `dir`
  and `include` entries, with the prefixes `xdg` and `~`, expanded by our own code (`fontconfig-parser` reads the process
  environment when it merges, so the run would depend on the developer's shell); else the usual directories when there is
  no such file. A headless run (`--headless`, `render`, `test`, a fake clock, a snapshot) reads no system directory without
  `KACHEL_FONT_DIRS`: `Policy::Headless` in the checker and in the run.
- **Order.** Project, then system, then the bundled font. A project family shadows a system family of the same name. The
  system catalogue is read lazily: a text that its face covers reads nothing; the first name that the project lacks, or the
  first missing character, reads it (`System::is_read`, test `a_covered_text_leaves_the_system_unread_and_a_missing_character_reads_it`).
  A system face is loaded into the database by its path (`Source::File`); a project face is read into memory. Each face has
  a family name of its own, `kachel-file:PATH#INDEX`, so a text gets exactly the face chosen. Every face of a `.ttc` is one.
- **Shared per directory list.** The catalogue and the coverage of each face are kept for the life of the process, per list
  of directories (`Shared`). A new system of the same directories, such as a hot reload makes, reads nothing again (test
  `two_systems_of_the_same_directories_share_one_catalogue`). Fonts installed while the shell runs are seen after a restart.
- **Coverage.** The characters of a face are its cmap (ttf-parser). A system face is mapped (`memmap2`), a project face is
  read into memory (`Face::mapped`): a project file may be written over while the program runs, and a mapped file that is
  written over ends the process (test `a_project_face_is_read_and_a_system_face_is_mapped`).
- **Characters that need no glyph.** Control characters and the default-ignorable code points (zero-width and bidi marks,
  the variation selectors, the soft hyphen, the word joiner, the tags; the ranges of Unicode 15.1 `DerivedCoreProperties`)
  are covered by every face. So a window title with U+200E is one piece, and `❤` + U+FE0F finds a face that has U+2764.
- **Clusters.** A text is split into its extended grapheme clusters (`unicode-segmentation` 1.14, Unicode 15.1): a flag,
  an emoji sequence with zero-width joiners, a Thai or Devanagari mark with its base, a base with its marks, each in one face.
- **Plan.** A missing run (consecutive missing clusters, all emoji or none) is drawn in the first face, in the order of the candidates, that has
  all its characters; when none has, each cluster goes to the first face that has all of its own; a cluster that no face has
  stays in the primary face (the bundled box, not searched again). The candidates are read one at a time and each at most
  once (`Faces`, test `candidates_are_read_one_by_one_and_the_search_stops_at_the_first_that_fits`).
- **Colour faces.** A face is a colour face when it has a CBDT, sbix, COLR or SVG table. For an emoji cluster (its first
  character has Emoji_Presentation in the ranges of Unicode 15.1 in `plan.rs`, or it has U+FE0F or U+20E3) the colour faces
  come first; for other text they come last. Test `an_emoji_is_drawn_by_a_colour_face_before_a_monochrome_one_and_other_text_the_other_way`.
- **Weight.** Once a run is in a family, the face of that family nearest to the text's weight (`Catalogue::nearest`, the CSS
  rule) takes the run when it has the run's characters too. So a family whose bold file sorts first still draws its regular
  text in the regular face (test `a_family_draws_the_face_of_the_weight_of_its_text`; golden `render/system_fonts`).
- **Variable fonts.** A face knows the range of its `wght` axis (`Face::weights`). It counts as having every weight of the
  range, and draws the weight that the text asks for. Noto Sans CJK is installed as such a font on NixOS, and its default
  instance is the thin weight 100, so without this all Japanese text was hair-thin. Test
  `a_variable_face_has_every_weight_of_its_range`; `#var` and `#var_bold` in the picture of `render/system_fonts`.
- **Emoji of the bundled font.** The bundled DejaVu Sans has some emoji (😀) as outlines and lacks others (🚀). A text in the
  bundled font therefore takes a system colour face for every emoji cluster that one has, and keeps the outline without one.
  A font that the text names keeps the emoji it has. U+FE0E asks for the text form of an emoji and is respected. Test
  `an_outline_emoji_goes_to_a_colour_face_that_has_it`. So the first emoji of a shell reads the system catalogue.
- **Limits.** No choice between the Chinese and the Japanese forms of a character by the language of the text: the family of
  the file decides (`Noto Sans CJK JP` for `日`).
- **Output.** `computed.font_fallback` lists, for a text that drew characters in system faces, the families in order of
  first use; it is absent otherwise. A name that is a system font is no W0018.
- **Checker.** `check` looks a name up among the system fonts with the policy of the run it precedes. A system font of the
  machine is found only on that machine (`guide` `styles.md` "System fonts").
- **Measurements** (release builds, `cargo build --release -p kachel-cli`; `before` is the merge commit `26277db`, `after` is
  this branch; both on headless sway with lavapipe, the real fontconfig directories and no `KACHEL_FONT_DIRS`, the sample bar
  of `examples/bar`, 7 runs each, VmRSS after 5 s in kB; script `.agent-notes/idle-sway.sh`):

  | case | before median (mean, min-max) | after median (mean, min-max) |
  |---|---|---|
  | sample bar, idle | 64008 (65374, 63956-70032) | 64156 (64164, 64052-64236) |
  | bar with `日 😀` in the clock row; after: `KACHEL_FONT_DIRS` = nixpkgs noto-fonts-cjk-sans and noto-fonts-color-emoji | 64532 (64488, 64372-64584) | 66304 (66271, 66120-66364) |

  The idle bar is about 0.15 MB higher (median). The title, with the real Noto CJK collection and the 10 MB colour emoji font
  mapped, is about 1.8 MB higher (median). The 7 runs of the base build have one outlier (70032) that the median ignores.
  No missing character on the idle bar; the title's characters are drawn by the faces named above.
- **Catalogue time** (release build, 1474 faces from 1429 nixpkgs font files linked into one directory; the first missing
  character of a text, which reads the catalogue and the coverages up to the face that has it; two runs each, two processes):

  | character | found in | run 1 | run 2 |
  |---|---|---|---|
  | U+2D00 | DejaVu Serif Condensed (2nd package file) | 75.6 ms | 68.8 ms |
  | U+1E900 | Noto Sans Adlam (late, 28th package file) | 223.6 ms | 220.9 ms |
  | U+10FFFD | nowhere (every candidate read) | 275.3 ms | 261.7 ms |

  This is over the 50 ms that a single step should take, and it is accepted: it happens once per process, only when a
  character is missing, and only a directory with many fonts reaches these numbers. The time goes into parsing the names of
  every face, not into disk reads. A worker for the catalogue is the way out if it shows in use.
- Not decided here: the choice of a face by the language of the text, a worker for the catalogue, and a re-scan of the
  system directories while the shell runs.

## Measured in #182 (M7-17, 2026-12-23)

The numbers of M7 beside those of M6 (`main` at 4652e7a, the M6 state; the branch `m7-182` at 419cd3a). Both binaries
are release builds of `kachel-cli`, stripped, and the same program is run by both: `examples/bar` of `main`. Commands
(scripts and logs in `.agent-notes/measure-182b/`, untracked):

- Size: `strip -o OUT target/release/kachel` (stripped as in M6), then `stat -c %s`.
- Compile: `kachel bench --json --compile-only --backend=jit|interp DIR`, 5 runs each; `compile_ms` of the bar.
- Reload: a copy of the bar is run headless with `--inspect-socket` and a fake niri; `bar.kl` gets `%H:%M:%S` for
  `%H:%M` and `kachel inspect ... reload` runs; `reload.status` `ms`, 5 runs per backend (the test
  `a_reload_of_one_file_of_the_example_bar_is_fast` makes the same edit).
- Idle: headless sway with `WLR_RENDERER=pixman` and lavapipe (`VK_ICD_FILENAMES`), `kachel run --no-reload
  --backend=jit`, VmRSS and Pss (`smaps_rollup`) after 5 s, CPU from `/proc/PID/stat` over the next 30 s; 3 runs each,
  medians. A text-only bar (no shader, image or font) is measured beside them.

| Measure | M6 (`main`) | M7 (`m7-182`) | Change |
| --- | --- | --- | --- |
| Stripped binary | 26,608,048 B | 30,809,704 B | +4,201,656 B (+4.0 MiB) |
| Compile, JIT (median, range of 5) | 58.6 ms (57.6-71.8) | 62.3 ms (61.5-62.8) | +3.7 ms |
| Compile, interpreter (median, range of 5) | 9.3 ms (9.3-9.5) | 13.5 ms (13.2-13.5) | +4.1 ms |
| Reload, JIT (median, range of 5) | 65 ms (47-77) | 49 ms (42-89) | -16 ms |
| Reload, interpreter (median, range of 5) | 25 ms (20-43) | 38 ms (21-48) | +13 ms |
| Idle `examples/bar`, VmRSS / Pss (median of 3) | 56.7 / 55.1 MB | 57.9 / 56.3 MB (`main`'s bar); 59.2 / 57.6 MB (M7's bar) | +1.2 / +1.2 MB; +2.5 / +2.5 MB |
| Idle text-only bar, VmRSS / Pss (median of 3) | 52.8 / 51.3 MB | 54.0 / 52.4 MB | +1.1 / +1.1 MB |
| CPU idle, 30 s (median of 3) | 0.03 % (bar), 0.00 % (text bar) | 0.03 % to 0.10 % (bar), 0.00 % (text bar) | - |

Read with care: the idle numbers are on sway with lavapipe, not on niri with the GPU, so they do not compare with the 26
MB of the acceptance list (the user's niri measurements are in STATUS). The text-only bar costs 1.1 MB more than on
`main`, so the criterion "a shell without shaders, images or fonts costs no more than before" is not met by 1.1 MB; the
cause is not measured. The reload times vary from run to run (the interpreter's range is 21-48 ms). A first full run,
aborted by a bug of the measuring script in its reload part, had noisier compile times (JIT 64-97 ms, interpreter 9-17
ms); the table holds the second full run only.

### On the user's niri (2026-12-23)

Real GPU, both binaries built with `nix build` (`main` at 4652e7a, M7 at e271b1e), `kachel run --no-reload --backend=jit`,
`/proc/PID/status` after 5 s, one run each:

| Binary and bar | VmRSS | RssAnon | RssFile |
| --- | --- | --- | --- |
| M6, M6's `examples/bar` | 43.7 MB | 12.0 MB | 31.6 MB |
| M7, M6's `examples/bar` | 47.2 MB | 13.0 MB | 34.1 MB |
| M7, M7's `examples/bar` | 48.6 MB | 14.1 MB | 34.4 MB |

The same bar costs 3.5 MB more with M7: 2.5 MB of mapped files (the binary is 4.0 MiB larger) and 1.0 MB of its own memory.
M7's bar adds 1.4 MB. The 26 MB of M6-13 are not reached by M6 itself in this measurement, so they are no measure for
M7; why M6 is higher than then is not known.

`scripts/idle-memory.sh BIN 2 wayland`: 47.8 and 48.0 MB, 0.00 and 0.10 % CPU. `scripts/panel-motion.sh BIN wayland`: the
calendar's slide takes 6.96 % CPU (M6: 6.5 to 6.7 %), median 1096 us per frame; under the budget of 7 %, over the goal of 5 %.

Pictures from pixels (`Image(Bytes)`, the variant `Pixels`): ADR 0106, "Built (#268)".
