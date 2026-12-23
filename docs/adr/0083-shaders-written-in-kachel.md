# 0083: Shaders written in Kachel

Date: 2026-12-23 · Status: accepted (decided by the user in the M8 grilling session). Implemented in M8. The points
under "Details" and the "Built" parts are proposed (decided by Claude, for review); where they differ, "Built" says what is there.

## Context
Since M7 a shader is a WGSL file (ADR 0079). The checker compares its `Params` with the record of the call, so a wrong type is
found (E0338), but the break stays: the parameters are written twice, in two languages with different type names, and
inference stops at the border. ADR 0079, point 8, left room for shaders in Kachel.

## Decision
1. **A shader is an ordinary function**, given to `Shader` in place of the path. Its parameter types are inferred; there is no
   `Params` struct and no new syntax:

   ```lua
   fn fade(input, p)
     input.content(input.pos) * p.amount
   end

   effect = Shader(fade, {amount = 1.0 ~ Smooth})
   ```

2. **WGSL files stay** as the second way, for shaders taken from elsewhere and for what the subset lacks. Kachel shaders are the
   recommended way; the examples and guides use them.
3. **The first argument is the name of a top-level function**, also of another package (`looks.fade`). Lambdas and functions in
   variables are refused, so that the check knows the shader and it has a stable name. Two shaders of the same function glide
   into each other, as two of the same file do.
4. **Values are converted at the call, by one rule.** A `Length` arrives as a `float` in logical pixels, a `Color` as a premultiplied
   `Vec4`. In shader code `vec4(#ff0000)` makes the same `Vec4` from a color.
5. **`content` is a field of the input** that only an effect gets. An effect used as a paint is therefore an ordinary type error, and a
   test can pass a `content` of its own.
6. **Shader functions also run on the CPU**, as any function does, for example in `kachel test`. The CPU computes with 64 bits
   and the GPU with 32, so small differences are allowed and documented. Drawing stays on the GPU; the CPU is no second renderer.
7. **The subset for the GPU** is checked for every function that a `Shader` call reaches:
   - allowed: `float`, `int` (32 bits there, no overflow check), `bool`, vectors, records, tuples, enums without payload, `let`, `var`,
     `if`, `match`, `while`, `for` over `range`, calls of own and imported functions;
   - refused: strings, arrays, maps, enums with payload, closures as values, recursion, `try`, `panic`, `state`, services.

   A violation is a diagnostic at the offending code, with a note at the `Shader` call that brings it to the GPU. Arrays of a
   fixed size are the first candidate for later.
8. **Agents see it.** The scene shows `"function": "looks.fade"` in place of `"file"`; `kachel dump --stage=wgsl [--function NAME]` prints the
   generated WGSL. Generated WGSL that naga refuses is reported as a defect of the compiler, not of the program.
9. **`effect` is allowed on a `Popup`**, as on a `Panel`. The popup's surface grows by the effect's `margin`. A press in the margin
   counts as a press outside the popup.

## Details (proposed)
- The function takes `(input)` or `(input, p)` and returns a premultiplied `Vec4`. The names of the parameters are free; `in` is a
  keyword. `input` is `{pos: Vec2, size: Vec2, scale: float, time: float, pointer: Vec2}`, for an effect also `content: fn(Vec2) -> Vec4`,
  with the meanings of ADR 0079.
- `content` is the one function value that the GPU accepts. It may be called and be handed to helpers, also as part of `input`.
- Parameters may be `float`, `Length`, `int`, `bool`, `Color` and vectors. `~` is allowed at the same ones as in ADR 0079; a vector jumps.
- `~`, `margin`, `time`, `pointer`, `settle` and Reduce Motion behave as in ADR 0079. A shader reads `time` or `pointer` when code that it
  reaches reads the field; an `input` used in a way that cannot be followed counts as reading both.
- A Kachel shader is `.kl` code, so an edit is an ordinary reload with the state kept (ADR 0034).
- The generated WGSL goes through the crate `kachel-shader`, as a user's file does; the renderer does not know the difference.
- Division by zero, NaN and infinity are not guaranteed to behave on the GPU as on the CPU.

## Alternatives
- A declaration of its own (`shader fade(...)`): new syntax for something a function already says.
- A closure whose captures become the parameters: no clear place for `~` and no stable names in `animations`.
- Removing WGSL files: the subset would have to cover all of WGSL, and ready-made shaders could not be used.
- `Length` and `Color` as types inside a shader: stricter, but nearly every line would need a conversion.

## Consequences
- A shader with an endless loop can still hang the GPU.
- Textures and images as shader parameters are not part of this.

## Built (#191)
Status of the build (decided by Claude, for review):
- The checker: the first argument of `Shader` is a string literal or a top-level function name (E0339 otherwise). The
  function's first parameter is the input; it is known in three forms: an open record whose fields the body reads (each
  read gives the field its type), a closed record that names the fields (`{pos: Vec2, size: Vec2}`), or the prelude's
  `ShaderInput` (`EffectInput` for an effect). A read of an unknown field, or of a field with another type, is E0345
  naming the field; so is `content` in a paint (it exists only in an effect). Other shape errors are E0345 too.
- Arguments: a `~` glides a `float`, a `Length` or a `Color` argument, as for a file; on a vector it is E0327 (a vector
  jumps). Parameters are packed by name; the WGSL struct members are `f_LABEL`, and the compiled file strips the prefix.
- Generic functions get one shader per call type. Their names are program-wide: `fn NAME`, then `fn NAME #2`, `#3`, in a
  fixed order (base path, function, parameter types); the scene shows `NAME` without the number.
- Lowering: a Kachel shader is a `ShaderFunction` of the program. `kachel-ir/src/wgsl.rs` generates its WGSL, monomorphised
  for the call's types, and checks it with naga. Text that naga refuses is E0026, a defect of the compiler.
- The GPU subset: numbers, booleans, `Length`, `Color`, vectors, records, `let` (a `let`; an assigned slot is a `var`),
  `if`, blocks, `return`, arithmetic, comparison, `not`, `and`, `or`, field reads, top-level constants, the functions of
  `std/math` (except `noise`), `min`, `max`, `abs`, `int` and `float`. Refused at the expression with E0346 (each place once,
  labelled at the `Shader` call that runs it): `match`, `while`, `for`, arrays, tuples, enums, strings, closures, `noise`.
- Known differences from the interpreter: `int(x)` saturates on the GPU and panics (E0507) on the CPU for NaN or a value
  outside i64; integer arithmetic wraps at 32 bits on the GPU and panics on overflow (E0501) on the CPU; `is_finite` on the GPU tests the
  `f32` range.
- The one shared check step (`attach_shader_functions`) runs in `check`, `run`, `render`, `test`, `dump`, `reload` and
  `bench`, and in the MCP server's headless run. `kachel dump --stage=wgsl [--function NAME]` prints the WGSL.
- The scene shows `"function": "NAME"` in place of `"file"`, and the parameters by name (a vector as its components).

## Built (#192)
Status of the build (decided by Claude, for review):
- The GPU subset of #191 grows to the forms the ticket names. `while` is a `loop` whose condition runs at each turn;
  `for i in range(a, b)` is a `loop` with a hidden counter `var` checked before the body and stepped in `continuing`, so a
  `continue` steps too; the bounds are evaluated once, in order. `break`, `continue` and early `return` work from nested
  blocks. `var` parts are assigned as members (`x.f = v`, `v.x = v`).
- `match` is a chain of tests with a flag, not a `switch` (its `break` means something else). Guards are tried after
  their pattern binds, in order. Tuples and records are one WGSL struct per type (`f0..` for tuples, `f_LABEL` for
  records). An enum without payload is its tag (`i32`); `==` on vectors, colours, tuples, records and enums compares the
  components (WGSL has no `==` on structs).
- `math.noise` is emitted as the same steps in `u32` and `f32` (`NOISE` in `wgsl.rs`); the values agree with the CPU to
  rounding. A place outside the `f32` range or not a number gives 0.
- Refused at the expression (E0346, each place once, labelled at the `Shader` call): as #191, plus a recursion through
  others names its cycle (`the recursion f -> g -> f`). A function of a package (no file of its own) is refused at its
  call, not in the package's file. A `range` that is no loop head is refused as a value.
- A program with errors is not lowered for its shaders (`attach_shader_functions`, and the shader step of the commands):
  its names may not resolve; its errors are reported.
- `kachel doc std/math`: each function says `gpu` (`--json`) and has a line in the text. All of them run on the GPU; a test
  in `kachel-ir` compiles every one, so a new function that cannot is found there.
- `while true` without a `break` or `return` is refused. Any other loop that never ends hangs the GPU: it cannot be known.
- The grid `render/kachel_shader_forms` draws each form and the CPU test of the same program compares them at three pixels
  of each box (`crates/kachel-cli/tests/shader_forms.rs`).

## Built (#193)
Status of the build (decided by Claude, for review):
- A `~` on a `Length` argument of a Kachel function glides, as on a file: the checker took a `Length` parameter for a
  non-gliding one (E0327), and a `Length` parameter was passed on as a `float` (E0338). A `Length` parameter keeps the
  type `Length` in the function's `p`; the GPU takes it as a float. A parameter written as `Color` is kept in the same way
  (it was E0338 for a colour).
- A record pattern on the input (`match input {pointer} => ...`) reads the named fields, as a field access does: until
  now such a read was not passed, so the shader rested. A comparison of the whole input reads all its fields. A read in a helper, and a `let {time} = input`, were found
  already.
- Two paints of one function glide into each other (their shape is the function, its use, the text hash and the
  arguments). A renumbered `#2` is a new text hash and a new name, so it shows its own shader after a reload. The
  paint pipelines are keyed by the hash, so nothing is keyed by the name alone.
- A reload of an edited function or helper, in the program or in a package, keeps the state; a faulty one keeps the
  look and prints E0345, E0346 or E0338 in `reload.status`. These worked already; they are tested in
  `tests/hot_reload.rs`.
- The sample bar's demo box has a hover paint with a stronger glow, which glides over 300 ms (`examples/bar/bar.kl`).

## Built (#194)
Status of the build (decided by Claude, for review):
- `effect = Shader(NAME, PARAMS, {margin})` takes a Kachel function, as a paint does. Its input has `content`, the
  picture of the element; `input.content(p)` samples it. `content` has no value on the GPU: it is never built or
  passed as a value. It is the one function value the GPU has, so a call of it samples the picture, and a helper may
  be given it (the helper's parameter is not in its WGSL signature). A function value that is not `content` is
  refused (E0346): a named function or a lambda handed to a helper, an `if` between function values, a helper that
  returns one, and a `var` that is assigned one. Each place is refused once, at the `Shader` call that runs it.
- `content` in a paint is E0345 (`content` exists only in an `effect`), at the call, with a note at the read when
  it is known. The check takes the use of the call (paint or effect); the diagnostic text names `content`.
- The input of a function that a `Shader` call uses is typed by the call, as a paint's is. A function that no call
  uses is not a shader: it takes `input: EffectInput` to be typed as an effect input. An unannotated function that no
  call uses is not refused by `check` (it is an ordinary function), so the annotation is what says it is for an effect.
- A Kachel effect is the same as an effect of a file for layout, hit testing, `hover`, `starting`, `exiting` and
  nesting; `kachel test` calls it as an ordinary function, with a `content` of its own (a lambda) if the test gives one.
- The scene shows `"function": "NAME"` in place of `"file"` for an effect as well as for a paint (`effect_json` and
  `shader_json` share `source_entry`).
- Checks: `render/kachel_effect` (PNG, helper paths and a nested effect; the same as the WGSL twin within one step per
  channel in `crates/kachel-cli/tests/shader_function.rs`), `test/shader_effect`, `inspect/effect` (hover, starting,
  exiting, bounds, clicks, the margin), `render_side/tests.rs` (an effect that reads the time keeps drawing, another
  one rests), `check/` cases for the refusals. The sample bar's demo box has a Kachel effect: a mirror that is the picture at rest (`amount` 0)
  and mirrored on hover, over 300 ms.
- Known difference: the sample bar's resting picture changes by one level in 11 pixels of the demo box, from the
  offscreen pass of the effect (the picture at `amount` 0 is the picture itself).

## Built (#195)
Status of the build (decided by Claude, for review):
- Point 2: the margin of a popup is the largest `margin` of the effects of its root, in any state: its own props and each
  modifier block (`hover`, `starting`, `exiting`, the blocks of the effects of the popup). It is rounded up to whole pixels
  (`popup_margin` in `render_side.rs`). A running or leaving effect counts, so the surface keeps its size while the popup
  opens, hovers and closes. Effects of children do not count: they are clipped at the surface, as before.
- Point 3: the picture is the content with the margin on each side (`paint_frame` in `render_tree.rs`); the content is painted
  at (m, m) by `Painter::shift`. On Wayland the wl_surface is larger by 2m, the window geometry is (m, m, w, h) and the input
  region is the content's rectangle (`set_margin` in `kachel-wayland/src/lib.rs`); the positioner keeps the content's size and
  anchor. A pointer position of the compositor is less the margin (`app.rs`). Without a margin no such request is made. A
  margin that changes resizes the surface by a reposition; a server without `xdg_wm_base` version 3 reopens the popup.
- Point 5: a press in the margin (`in_margin`, `margin_press` in `render_side/input.rs`) is a press outside the popup: it
  dismisses what a press outside dismisses, and its nodes get nothing. Hovering the margin hovers nothing.
- Point 6: the scene keeps `position` and `size` of the content and shows `margin` on the surface only when it is above 0.
  The `x` and `y` of the inspector's `click` and `pointer`, and of `BackendEvent::Pointer`, are the content's, as the bounds of
  the tree are.
- Tests: `inspect/popup_effect` (the ring, the margin presses, `starting`, `exiting`, the nested popup, the edges), the render
  side test `the_pointer_a_popup_effect_reads_is_in_the_content`, `wayland_sway.rs` `a_popup_with_a_margin_on_sway` (both
  backends: the content on the same pixels, the ring on four sides, presses in the margin over the desktop and over the bar,
  the right edge, the ring while leaving), `check/popup_effect` and `check/popup_effect_refused` (the codes of a panel),
  `inspect/record_margin` (the strip has the margin with the ring, opening and closing) and `inspect/sample_bar` (the tooltip's
  halo).
- Not in this ticket: a panel's surface does not grow (point 7).

## Built (#196)
Status of the build (decided by Claude, for review):
- The examples use Kachel functions where they used WGSL files: `gloss.wgsl` is the function `highlight`
  (`examples/bar/bar.kl`), `fade.wgsl` the function `fade` (`examples/bar/calendar.kl`), `start.wgsl` the function
  `start_shape` (`examples/xp/taskbar.kl`) and `unfold.wgsl` the function `unfold` (`examples/xp/menu.kl`). The four
  files are deleted. `render/shaders` and `render/effect` still draw WGSL files: the second way stays, for ready-made
  shaders and for what the subset lacks.
- The guide `docs/guides/styles.md` describes the Kachel function first, then the file; `docs/LANGUAGE.md`, the
  diagnostic texts of E0338 and E0339, and the description of `Paint` in the prelude say the same.
- The proof: the four recorded actions (the sample bar's calendar opening and closing, the XP menu opening and closing)
  differ from the WGSL versions by at most 1 of 255 in one channel; the rest of each record's JSON is equal but for
  shader names.
- Measured in the container (2 cores), release binaries, medians of 10; compile is `kachel bench --compile-only`, reload is
  the `ms` of `reload.status` after an edit of `bar.kl`:

  | Binary and bar | Compile JIT | Compile interp | Reload JIT | Reload interp |
  | --- | --- | --- | --- | --- |
  | M7, bar of M7 | 68 to 78 ms | 16 ms | 47 to 49 ms | 13 to 33 ms |
  | M8, bar of M7 | 70 ms | 18 ms | 50 ms | 21 ms |
  | M8, bar before #196 | 105 ms | 49 ms | 86 ms | 57 ms |
  | M8, bar of #196 | 105 ms | 51 ms | 84 to 89 ms | 61 to 64 ms |

  The change of the two files to functions costs about 2 ms on the interpreter and nothing measurable on the JIT. A bar without
  Kachel shaders compiles about as fast as with M7. The first Kachel shaders of the bar (the demos of #191 to #195) cost about
  30 ms on both backends ("Built (#198)" says where they go). The stripped binary has 32.2 MB, against 30.8 MB for M7.

## Built (#197)
Status of the build (decided by Claude, for review):
- `examples/paper` is the demo: a strip of paper per output (the focused window and the clock), a calendar and a window list as
  notes. Every graphic is a Kachel function of `paper.kl`, built from `math.noise`: `sheet`, `underline`, `ring` and the
  effect `note`. There is no picture file.
- A note is a popup with `effect = Shader(note, {open, tear, seed}, {margin = 40px})`: `starting` glides `open` from 0 in
  320 ms (it unfolds), `exiting` glides `tear` to 1 in 700 ms (it tears, drifts apart, tilts and fades). The tilt is smaller
  for a tall note, so that its halves stay in the margin.
- A popup or a panel that came back while it left jumped to its values at rest. It now glides from what it shows (ADR 0077).
- Nothing is drawn at rest: no shader of the example reads `time`.
- Tests: `inspect/paper` (scene, look, tear, return, rest, the window list) and `inspect/lifecycle_surfaces` (a panel that
  returns, also one that a component builds).

## Built (#198)
Status of the build (decided by Claude, for review). The review of M8 found these defects; each has a test:
- `math.pow` was WGSL's `pow`, which leaves a base of 0 or less to the driver: `pow(-2.0, n)` drew 0 for an `n` that is no
  literal, and `pow(0.0, 0.0)` drew 0. It is now `kl_pow` (`POW` in `wgsl.rs`) with the values of the CPU: a negative base
  with a whole exponent has its value, with any other exponent NaN, and the exponent 0 gives 1.
- `math.is_nan` was `x != x`, which a driver may take for false. `is_nan` and `is_finite` now test the bits.
- An int `/` or `%` by a zero that naga can see, also through a `let`, was E0026; it is now a value of the run (`x / 0` is
  `x`, `x % 0` is `0`). The literal `-2147483648` was refused and is accepted. A float literal that is not finite in 32 bits
  was E0026 and is E0346, as an int literal is.
- The boxes f18 to f20 of `render/kachel_shader_forms` compare `pow`, `is_nan` and `is_finite` with the CPU.

The ~30 ms that the bar's shaders cost (#196), measured on the interpreter: 8 ms are the import of `std/math`, which the bar did not have
before; 11.5 ms are a second lowering of the whole program, since the shaders are made from the lowered program before it runs; the
rest is about 2 ms per shader for its instances and WGSL and 0.7 ms for naga. Of the 2 ms, 1.5 went into instances of the whole
program, made again for each shader. Two changes:
- A shader makes instances only of what it reaches (`monomorphize_shader`).
- A reload lowers the program once (`lower_with_shaders`). `run` and `check` still lower it twice: the check runs on another thread than
  the program, and a lowered program cannot change threads.

| Binary and bar | Compile JIT | Compile interp | Reload JIT | Reload interp |
| --- | --- | --- | --- | --- |
| M8 with the bar of #196, before | 105 ms | 51 ms | 84 to 89 ms | 61 to 64 ms |
| M8 with the bar of #196, after #198 | 101 ms | 45 ms | 76 ms | 35 ms |

The stripped binary has 32,214,488 bytes, against 30,809,704 for M7 (+4.6 %). A headless shell without shaders (`examples/busy`)
rests at 0.00 % CPU with both, and at 6.8 MB against 6.6 MB of M7; on the user's niri
M6's `examples/bar`, which has no shaders, takes 43,372 kB VmRSS (RssAnon 12,540, RssFile 30,780), against 47.2 MB with M7 (ADR 0079). The
user accepted the CPU use at idle and of the paper shell's tear there; no number was taken.
