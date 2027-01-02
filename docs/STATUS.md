# Status

Last update: 2027-01-02

## Where we are
M1 to M6 are done and merged into `main` (M6 "Look and motion", #130, PR #148). The test overhaul (#150, tickets
#152-#162, integration branch `test-overhaul`), which cuts the golden suite by theme (ADR 0080), is done and merged (PR
#164). #163 is fixed (PR #165). Now: M7 "Freedom" (#151, tickets #166-#182 as M7-01 to M7-17, integration branch
`m7-freedom`, strictly one after another; SPEC 10.8): the render thread (ADR 0078), custom shaders, images and fonts
(ADR 0079). Done: #166 (the open details), #167 (the program side and the render side exchange messages only), #168 (on
a display the render side has its own thread, `kachel-ui/src/link.rs`: motion, hover and press go on while a handler is
busy), #169 (a request waits for a running handler, a panic and a reload while a handler is busy, sway runs), #170 (a
moving panel is drawn once as a texture and then moved, ADR 0078; frame log field `texture`), #171 (`Shader(PATH,
PARAMS)` is checked against its WGSL file and drawn as a paint, ADR 0079; render golden `render/shaders`), #172 (the
gliding parameters of a shader, its `in.time` and `in.pointer`: a shader that reads the time keeps its surface drawing
while it is visible, ADR 0079), #173 (M7-08): the watch follows `.wgsl` files, a shader file edit reloads with the state
kept, and a faulty or deleted file keeps the running look (the shader tests of `hot_reload.rs`). #174 (M7-09): `effect =
Shader(...)` draws the element with its children as the picture `content(pos)` of a shader of kind effect, over its box and
margin; nested effects, a moving panel with an effect inside, and a glide that draws the content once (ADR 0079, guide
`styles.md` "Effects", render golden `render/effect`). #175 (M7-10): `Image(PATH)` and `Image(PATH, {slice, fit})` draw a PNG
as a paint: `fit` Stretch, Contain or Cover, `slice` as nine slices with mip levels, checked when fixed (E0336), read at first
use when computed; the new crate `kachel-image` decodes it for checker and renderer (ADR 0079 "Chosen in #175", guide
`styles.md` "Images", render golden `render/images`, a faint pill behind the bar's clock). #176 (M7-11): `Image` draws an
SVG too, rastered by `resvg` (no text, no files, no network) at the size it is shown in device pixels; each element keeps its
raster while its size rests, stretches it during a glide, and makes it again at rest (ADR 0079 "Chosen in #176", guide
`styles.md` "Images", render goldens `render/svg_images` and `render/svg_images_scale2`, check golden `check/svg_file`). #177
(M7-12): a computed `Image(PATH)` is read on a worker thread (one generic worker of jobs and results): it is `loading` until
the loop takes the result, then `ready` or `failed` (a warning W0017 on stderr, once per path and change of its file); a
picture that no element shows is freed, and an SVG over 512 device pixels a side is rastered on a worker on a display.
Hot reload of pictures: a fixed picture's file is a reload (new check, the states kept, a broken file keeps the look);
a computed picture's file is read again with its old picture kept until the new one is ready; the next generation keeps
the pictures it had ready; `--no-reload` turns both off (ADR 0079 "Chosen in #177", guide `styles.md` "Images", guide
`tools.md` "Hot reload", inspect golden `inspect/images`, hot reload tests `crates/kachel-cli/tests/hot_reload.rs`).
Saving `examples/bar/pill.png` reloads the example bar (a fixed picture). Open: a FIFO that nothing writes holds a
fake-clock run (see ADR 0079). #178 (M7-13): `font = "Name"` draws a text in a family of the project's `fonts/` (TTF and
OTF, `kachel-font`); `font` is inherited, `font = ""` is the bundled font, the face is chosen by weight by the CSS rule and
read at first use; W0018 for a family no file has, W0019 for a file that is not a font; a font file change is a reload when
the program uses `font`; the demo clock is in `Kachel Mono` (ADR 0079 "Chosen in #178", guide `styles.md` "Fonts", render
golden `render/fonts`, inspect golden `inspect/fonts`, check goldens `check/font_*`). #179 (M7-14): system fonts (a name
the project lacks is looked up in the system directories; `KACHEL_FONT_DIRS` replaces them; headless runs read none
without it; the catalogue is read lazily and shared per directory list) and a fallback in system faces for characters
the font lacks (grapheme clusters, colour faces first for emoji, the nearest weight of the family,
`computed.font_fallback`) (ADR 0079 "Chosen in #179", guide `styles.md` "Fonts", render goldens `render/system_fonts*`,
check golden `check/system_fonts`). Variable fonts draw the weight of the text, and an emoji in the bundled font takes a
colour face. #180 (M7-15, both parts): a text that does not fit its box ends in "…" (ADR 0081, `Text` with
`computed.ellipsis`, guide `styles.md` "Text values", render goldens `render/text*`, `render/system_fonts`). The XP
taskbar `examples/xp` (bottom bar per output: start button with a shader for its rounded right corners, window list with
focus and urgent looks and tooltips, clock tray; ORIGIN.md names every graphic and the font; inspect goldens
`inspect/xp_taskbar` and `inspect/xp_taskbar_many`, check golden `check/xp_taskbar`). #181 (M7-16): `niri.spawn(argv)`
starts a program as a child of niri, so it outlives the shell (ADR 0082; an empty argv is E0512; goldens
`run/niri_focus_window`, `run/niri_spawn_empty_argv`, socket and fake tests). The start menu `examples/xp/menu.kl` opens
above the bar on the start button, its panel revealed by `unfold.wgsl` (an effect, now also on a `Panel`); its entries
and icons are in `programs.kl` (the user edits the entries), and each window button has its program's icon (`icons/`,
ORIGIN.md). Goldens `inspect/xp_menu` (open, start, close, Escape, press elsewhere) and `inspect/xp_taskbar` (icons).
Headless now places a panel beside the bars, as the compositor does (ADR 0073, "Changed in #181"). Open: the look and
the CPU use on niri, for the user. Next: #182.
#182 (M7-17, the fixes of the final review of M7): an empty panel or popup is at least 1 x 1 px (`popup_size`; unit test
`an_empty_popup_is_at_least_one_pixel`; golden `inspect/panels`, the last panel is 1 x 1); a popup that the compositor
dismissed while it leaves is not opened again (`render_side` test
`a_dismissed_popup_that_is_leaving_is_not_opened_again`); a running raster job keeps its entry (`raster` test
`a_running_job_keeps_its_entry_when_no_frame_shows_its_key`); a panel that is resized only in its margin, zone or
keyboard mode is not waited for (unit tests of `resize_waits_for_configure` in `kachel-wayland`; the sway test
`a_panel_maps_on_open_and_unmaps_on_close_on_sway` moves the margin and finds the panel there, but does not show the old
wait: it is not known whether sway answers such a change with a configure); images are read up to 64 MiB
(`kachel-image` tests, at and over the limit); a shader's `in` used whole reads time and pointer (`kachel-shader` test);
one diagnostic per broken shader file, whatever the spelling of its path (`kachel-sema` tests); `demultiply` and the
effect margin no longer overflow (`kachel-render` tests); the run's panics are kept when the render side fails
(`kachel-cli/src/main.rs`: only the helper `keep_panics` has a unit test; no program that makes both a panic and a
render error in one run was found); the CLI socket tests wait for a connection (`common::wait_for_connection`). W0017 is
once per path, and again when its file is written. `explain E0340` accepts `fn paint(in: Input)` (golden
`explain/e0340`). The documents: `LANGUAGE.md` names `Shader`, `Image`, `effect` and `font` with a pointer to `kachel
doc guide styles`; `tools.md` lists which files cause a reload and which only a new picture; `styles.md`, `tools.md` and
ADR 0079 say the same. Measured (ADR 0079 "Measured in #182"): the stripped binary is 30.8 MB against 26.6 MB on `main`
(+4.0 MiB), the JIT compile of `examples/bar` 62 ms against 59 ms, the interpreter's 13.5 ms against 9.3 ms, the reload
49 ms against 65 ms (JIT); idle on sway with lavapipe, a text-only bar uses 1.1 MB more than on `main` (not within "no
more than before"). Open, for the user on niri: (1) hover and animations go on while a handler blocks for 2 seconds
(#182); (2) the calendar's slide takes at most 5 % CPU, or the budget the user decided (#182); (3) the sample bar idles
at 0.0 % CPU and at most about 26 MB VmRSS (#182; the sway numbers above are not this measure); (4) the cost of a shell
without shaders, images and fonts (#182, 1.1 MB more on sway, the cause not measured); (5) the XP menu opens smoothly on
niri and its CPU is recorded, and the user accepts its look (#181). These checks are done, see below.
Measured by the user on niri (2026-12-23, ADR 0079): the same bar uses 47.2 MB with M7 and 43.7 MB with M6 (so the 26 MB no
longer hold for M6 either), idle 0.0 to 0.1 % CPU, the calendar's slide 6.96 % CPU.
The user accepted both numbers (budget 7 %) and the look and the smooth menu of `examples/xp` (#181). The user also
confirmed on niri that hover and animations go on during a 2-second handler (`examples/busy`). **M7 is done.**
#85 (the JIT within 2x of C) stays open without a milestone.

## M8 specified
M8 "Shaders in Kachel" was settled with the user in a grilling session (2026-12-23), spec issue #184. Decisions: shaders as ordinary
Kachel functions, with WGSL files as the second way (ADR 0083); vector types, mixed arithmetic and `math.noise` (ADR 0084); `record`
for agents (ADR 0085); the CLI on clap with completions and unchanged commands (SPEC 11.6). "Editor and theming" is now M9, the later
milestones moved by one (SPEC 13). Order: clap, `record`, vectors and math, the shader compiler (paint, then effect), the examples, the
paper demo and the final measurement. The "Details" of the three ADRs are proposed by Claude, for review. Tickets #185-#198 (M8-01 to
M8-14, milestone M8, native "blocked by" dependencies), integration branch `m8-shaders-in-kachel`, strictly one after another.
Done: #185 (M8-01): all commands are parsed by clap (`crates/kachel-cli/src/cli.rs`), with `--help`, `--version`, suggestions and
`kachel completions bash|zsh|fish` (guide `tools.md`, goldens `usage/*`, `tests/usage.rs`; the binary grows by 0.8 MB, SPEC 11.6).
#186 (M8-02): the inspector method `record` does an action and gives a film strip as one PNG (`kachel-ui/src/strip.rs`, E0036 on a
real clock, guide `inspector.md` "Seeing an animation", golden `inspect/record`, ADR 0085 "Built"); `settle` at rest on a real clock is
now E0014.
#187 (M8-03): `record` also answers the course of the elements that change (`course`: box, opacity and shader arguments at each
frame), records a fixed time with `for=2s`, leaves out the picture with `png=false`, and is a tool of `kachel mcp`.
#188 (M8-04): `Vec2`, `Vec3`, `Vec4` in the whole language (guide `vectors.md`, ADR 0084 "Details", E0341 to E0343, goldens
`run/vectors`, `inspect/vector_state`). An assignment to a part of a `state` (`rec.x = 1.0`) now reaches the state.
#189 (M8-05): `Vec * float`, `float * Vec` and `Vec / float`; an open operand beside a vector is a `float` (ADR 0084 "Mixed
operands").
#190 (M8-06): the functions of `std/math`, `min` and `max` have vector forms, chosen at the call by an argument that is known to be a
vector (`VECTOR_FORMS` in `kachel-std`, E0344), and `math.noise` (ADR 0084, guide `vectors.md`, golden `run/vector_math`).
#191 (M8-07): `Shader(NAME, PARAMS)` with a top-level Kachel function draws a box: the compiler is `kachel-ir/src/wgsl.rs`, the
text is shown by `kachel dump --stage=wgsl`, refusals are E0345 (shape of the function) and E0346 (outside of the GPU subset);
the prelude has `ShaderInput` and `EffectInput` (ADR 0083, guide `styles.md`, golden `render/kachel_shaders`).
#192 (M8-08): the whole GPU subset: `var`, `while`, `for`, `match`, tuples, enums without a payload, `==`, `math.noise`; every
form is compared with the CPU (`render/kachel_shader_forms`, ADR 0083).
#193 (M8-09): Kachel shaders glide, follow the time and the pointer (also through helpers) and reload with the state kept
(ADR 0083, `inspect/shader_motion`, `tests/hot_reload.rs`).
#194 (M8-10): `effect = Shader(fade, PARAMS, {margin})` takes a Kachel function: `content` is the picture (E0345 in a
paint, E0346 for a function value other than `content`), golden `render/kachel_effect`, guide `styles.md`.
#195 (M8-11): `effect` on a popup: its `margin` grows the surface (the content keeps its place and its bounds; a press in
the margin is a press outside; the picture is in the film strip; the sample bar's date tooltip has a halo). Wayland: window
geometry and input region of the content, `wayland_sway.rs` `a_popup_with_a_margin_on_sway`; ADR 0083 "Built (#195)".
#196 (M8-12): the examples' shaders are Kachel functions (`highlight`, `fade`, `start_shape`, `unfold`); the four WGSL files are gone,
and the guide `styles.md` describes Kachel functions first. The four recorded actions differ by at most 1 of 255 (ADR 0083 "Built (#196)").
The bar compiles in 105 ms (JIT; M7 68 to 78) and 51 ms (interpreter; M7 16); about 30 ms of it come from its Kachel shaders.
#197 (M8-13): the paper shell `examples/paper`, with all shaders in Kachel: notes that unfold and tear (golden `inspect/paper`,
ADR 0083 "Built (#197)"). A popup or a panel that returns while it leaves glides back instead of jumping (ADR 0077).
#198 (M8-14): the review of M8: `math.pow` and `math.is_nan` of a shader have the values of the CPU, a visible int division by zero, the
smallest int and a float literal outside 32 bits no longer end in E0026 or a wrong refusal, and a shader compiles only what it reaches; a
reload of the bar takes 76 ms (JIT) and 35 ms (interpreter), before 84 to 89 and 61 to 64 (ADR 0083 "Built (#198)").
Confirmed by the user on niri (2026-12-23): the look of the bar, the XP taskbar and the paper shell, and the cost: 43,372 kB VmRSS for M6's
bar, which has no shaders (M7: 47.2 MB). The CPU use at idle and of the tear was accepted without a number.
**M8 is done**; pull request #199 to `main`.

## M9 specified
M9 "Editor" was settled with the user in a grilling session (2026-12-23), spec issue #200. Decisions: `kachel lsp`, a tree-sitter
grammar and a Neovim plugin, without `kachel serve` (ADR 0086); error nodes (ADR 0087); `kachel fmt` (ADR 0088). Theming is now M10, the
later milestones moved by one (SPEC 13). Tickets #201-#213 (M9-01 to M9-13, milestone M9, native "blocked by" dependencies), integration
branch `m9-editor`, one after another. M9 in progress: #201 done (the tree-sitter grammar and its tests, ADR 0086); #202 done (the Neovim plugin `kachel-nvim` and its
headless test, ADR 0086); #203 done (`kachel lsp` with diagnostics of unsaved text and quick fixes, the overlay of the
loader; ADR 0086 "Built (#203)"); #204 done (hover, definition, references and symbols in `kachel lsp`; the embedded
standard packages are read-only files in the cache directory; ADR 0086 "Built (#204)").
#205 done (error nodes in expressions and statements: a syntax error no longer hides
type errors; labels that point into another file of the package no longer panic; ADR 0087 "Built (#205)").
#206 done (the same for heads, enums, aliases, types and patterns; ADR 0087 "Built (#206)").
#207 done (completion of names and of the contents of a package, `kachel query complete` and `kachel lsp`; ADR 0086 "Built (#207)").
#208 done (completion of record fields, props, modifier blocks and expected variants; ADR 0086 "Built (#208)").
#209 done (signature help, inlay hints and document colors in `kachel lsp`; ADR 0086 "Built (#209)").
#210 done (rename in `kachel lsp` and `kachel query rename`, codes E0037-E0041; ADR 0086 "Built (#210)"). The props of a component
can have a named type now (`component A({a}: P)` was E0301).
#211 done (`:Kachel explain`, `:Kachel annotate`, `:Kachel run`; ADR 0086 "Built (#211)").
#212 done (`kachel fmt`, formatting in `kachel lsp`, the examples are formatted and a test keeps them so; ADR 0088 "Rules").
#213: reviewed and measured (ADR 0086 "Review of M9"). Accepted by the user on 2026-12-24. Merged into `main` (PR #214). Next: M10 (theming, SPEC 13).

## M10 specified
M10 "Theming" was settled with the user in a grilling session (2026-12-24), spec issue #215. Decisions: Kachel ships capabilities, not
shell features (ADR 0089); package state (ADR 0090); background surfaces, JPEG and WebP (ADR 0091); `kachel/material` and `std/color`
(ADR 0092); `std/fs` (ADR 0093). No templates for other programs; niri's KDL moved to M11, video is an open question (SPEC 14). The
"Details" of ADR 0090 to 0093 are proposed by Claude, for review. Tickets #216-#231 (M10-01 to M10-16, milestone M10, native "blocked
by" dependencies), integration branch `m10-theming`, strictly one after another. Next: #216 (package state).
#216 to #230 are done. #231: reviewed (ADR 0089 to 0093 and the stories of #215) and measured (ADR 0091 "Measured in #231"); the review
added the accent row of the picker (story 48), three repairs of `fs.write` (ADR 0093) and tests. Accepted by the user on niri on 2026-12-24 (numbers in ADR 0091). The reload of the
example, then about 150 ms, is under the goal of ADR 0053 again since #233.

## M11 specified
M10 is merged into `main` (PR #232). M11 "Monitor management" was settled with the user in a grilling session (2026-12-24), spec issue
#234. Decisions: `niri.monitors` and its action (ADR 0094); files of the shell that niri includes, `config.kdl` is never written
(ADR 0095); `on_drag` (ADR 0096). The editor, the monitor profiles and the confirmation are Kachel code in `examples/bar`. The "Details" of
the three ADRs are proposed by Claude, for review; those of ADR 0090 to 0093 and ADR 0082 are accepted. #233 (the reload) is the first
ticket; #85 stays open without a milestone.
Tickets #233 and #235-#244 (M11-01 to M11-11, milestone M11, native "blocked by" dependencies), integration branch `m11-monitors`,
strictly one after another.
#233 done: a reload does again only what an edit changed (ADR 0097); an edit within a line of `examples/bar` takes 51 to 66 ms (before
149 to 162 ms).
#235 done: `niri.monitors` lists the connected monitors, also those that are off; the fake niri plugs and unplugs them. Open: the
check on niri of which changes are not noticed (ADR 0094).
#236 done: `niri.change_monitor` changes a monitor; the fake niri applies the change and places the monitors as niri does.
#237 done: `on_drag` on every element, driven headless with `pointer` (ADR 0096). Open: the check on the display of the user.
#238 done: a click on a monitor in `examples/bar` opens the editor, where boxes are dragged or moved with the arrow keys (`arrange.kl`,
`monitors/`). Found on the way and fixed: the interpreter lost the types of a generic component.
#239 done: an unconfirmed change goes back after 15 seconds; `shell.on_change` runs a handler when a value changes (ADR 0098).
#240 done: mode, scale, rotation, flipping, VRR and on/off in the editor (`monitors/settings.kl`); the inspector takes `node=#ID`.
#241 done: a confirmed arrangement goes to `kachel/outputs.kdl` for niri (`included/`, `monitors/kdl.kl`, guide `monitors`).
#242 done: the settings of each set of monitors are remembered and come back with it (`monitors/profiles.kl`).
#243 done: the borders of niri take the colors of the theme (`borders.kl`, `kachel/colors.kdl`).
#244: reviewed (the spec #234, ADR 0094 to 0098) and measured. A reload of `examples/bar` takes 58 to 94 ms (ADR 0097 "Settled in #244"); memory
and CPU during a drag are in ADR 0096. Found and fixed: a panel or popup kept its old buffer scale when the scale of its output changed; a refusal that
comes after Keep left the editor waiting. The user tested the whole list on niri and accepted it (2026-12-25). **M11 is done** and merged into `main`.

## M12 specified
M12 "Windows" was settled with the user in a grilling session (2026-12-25), spec issue #246. Decisions: ordinary windows in the process and
on the program thread of the shell (ADR 0099); `Scroll` (ADR 0100); `TextField` and the focus by Tab (ADR 0101). Isolated parts and several
programs were discussed and put off without a milestone (SPEC 14). "Daily shell" is now M13, "Complete shell" M14 (SPEC 13). The "Details"
of the three ADRs are proposed by Claude, for review. Tickets #247-#257 (M12-01 to
M12-11, milestone M12, native "blocked by" dependencies), integration branch `m12-windows`, strictly one after another.
#247 done: the element `Window` headless (ADR 0099 "Settled in #247"): scene kind `window`, inspector method `window` (`close`, `resize`, E0042),
goldens `inspect/windows`, `windows_motion`, `windows_panic`. #248 done: windows on Wayland as `xdg_toplevel` (sway test `a_window_is_sized_closed_and_focused_by_sway`), and a window demo in
`examples/bar` (the small square after the drag knob). Open for the user: the first size on niri (ADR 0099 "Settled in #248"). #249 done: `shell.window` for windows
that belong to no output, and windows that keep surface, size and state across a hot reload (golden `inspect/shell_window`, sway test
`a_window_of_the_shell_outlives_its_output_and_a_reload_on_sway`). #250 done: the monitor editor of
`examples/bar` is a window that stays when a monitor goes (ADR 0094 "Settled in #250"). #251 done: Tab and Shift+Tab move the focus over
the elements that are `focusable` (by default those with `on_click`); Enter and Space click the focused one; the block `focused` gives the
look while the focus shows; a held key repeats at the compositor's rate (`kachel-wayland/src/repeat.rs`); the inspector `key` takes `repeat`
and replies `clicked` (ADR 0101 "Settled in #251", proposed by Claude). Goldens `inspect/focus`, `inspect/focus_keys`, `check/blocks`;
sway test `a_tab_moves_the_focus_in_a_window_and_a_held_key_repeats_on_sway`. #252 done: `Scroll` (ADR 0100 "Settled in #252",
proposed by Claude): a box that shows a part of its children along one axis, moved by the wheel and the touchpad; the offset is kept
by the render side (a clip in the draw list; a hot reload keeps it). The inspector method `scroll` and the scene field `scroll`.
Goldens `render/scroll`, `inspect/scroll`. The bar, the keys and the focus into view come in #253. #253 done: the bar of
`Scroll` (`bar_width`, `bar_color`; the thumb is dragged with the pointer), the arrows, Page Up and Down, Home and End scroll
when no `on_key` takes them, Tab scrolls the focus into view (ADR 0100 "Settled in #253", proposed by Claude). Measured with
1,000 entries (ADR 0100): 23 ms a frame while scrolling. M12 leaves it at that; before a list of many hundred entries comes,
that frame is to be profiled. Goldens `inspect/scroll` (bands E to G), `render/scroll`; the inspector `key` replies `scrolled`. #254 done: `TextField` (ADR 0101 "Settled in #254", proposed by Claude): one line of text
the program owns, with its cursor, the keys it edits, click, Tab and `autofocus`; the inspector `type`; dead keys through xkb.
The window demo in `examples/bar` has one. Goldens `render/text_field`, `inspect/text_field`, `inspect/sample_bar`. #255
done: the selection (Shift with the cursor keys, Ctrl+A, a drag, a double click), `selection_color`, and Ctrl+C, Ctrl+X
and Ctrl+V through the clipboard of the backend: on Wayland the `wl_data_device`, tested on sway; headless the run's
clipboard, which `clipboard.get` and `clipboard.set` read and set (E0043 on a display) (ADR 0101 "Settled in #255",
proposed by Claude). Goldens `inspect/text_field` and `inspect/sample_bar`, `render/text_field`. #256 done: the wallpaper
picker is a window (`title` "Wallpaper", 704 x 520 px, min 320 x 300 px) with a `TextField` that filters the pictures by
their names, the pictures scroll and fill the room that is left, Return chooses the first match, and the keyboard alone
reaches every picture (Tab, Enter, Escape). Goldens `inspect/bar_picker`, `inspect/bar_wallpaper`, `inspect/bar_borders`;
Rust tests `the_picker_follows_its_directory`, `the_picker_without_a_background_changes_the_colors`,
`the_remembered_choice_survives_a_restart`. #257: reviewed (the spec #246, ADR 0099 to 0101) and measured (ADR 0099
"Measured in #257"): with the windows closed the runtime needs what it needed at the end of M11; a usual reload of `examples/bar` takes 74 to 78 ms.
Fixed: a paste ends after 10,000 characters, a bar of a `Scroll` that is dragged while its box is empty, outdated explain
texts and guides. M12 was
accepted by the user on niri on 2026-12-25. Next: M13 "D-Bus".

## M13 specified
M13 "D-Bus" was settled with the user in a grilling session (2026-12-26), spec issue #259. "Daily shell" was split: M13 has D-Bus,
notifications, media players and the tray; M14 "Launcher and audio" has the launcher, PipeWire, the OSD and the clipboard history; "Complete
shell" is now M15 (SPEC 13). Decisions: D-Bus as client and server in the language (ADR 0102), notifications (ADR 0103), media (ADR 0104),
the tray with menus (ADR 0105), icon names and pictures from pixels (ADR 0106), and a wider line for what is built in (ADR 0089 "Amended for
M13"). The "Details" of ADR 0102 to 0106 are proposed by Claude, for review. The tickets are accepted in the container, without the user's
machine; the user checks once at the end. Tried on 2026-12-26: niri 26.04 runs in the container, nested in a headless sway with Mesa's
software EGL, and answers `niri msg` and `grim`. Since #260 the bar, clicks and keys run in it too; other programs are not tried yet. Tickets #260-#275
(M13-01 to M13-16, milestone M13, native "blocked by" dependencies), integration branch `m13-d-bus`, strictly one after another. #260 done:
niri runs nested in a headless sway with its own bus, started by `scripts/nested-niri.sh` (ADR 0032 "The nested niri (#260)", proposed by
Claude). Tests `tests/nested_niri.rs` (the bar, click, keys, workspaces, screenshot, the end of the setup, a command, a broken configuration, the directory length), about 10 s.
The fix of a lost letter in a window, panel or popup: the answer of a field takes the text of its bar's newest tree (ADR
0101, point 5; #260).
#261 done: `shell.activation_token(f)` gives a click's handler an `xdg_activation_v1` token, which niri 26.04 accepts from a bar
(ADR 0103, point 5 and "Details"; `tests/nested_niri.rs`).
#262 built (calls of `kachel/dbus` on the session and system buses, the values, errors and limits, `--fake dbus` and `--real dbus`;
ADR 0102, "Built (#262)"; `tests/dbus.rs` on a private bus; guide `dbus`).
#263 done (properties, names and signals as sources and handlers, on the fake and on the real bus: the protocol in
`dbus/follow.rs`, the I/O in `dbus/real.rs`; a run hands on its output before it waits; ADR 0102, "Built (#263)"; `tests/dbus.rs`
on a private bus; guide `dbus`).
#264 built (`kachel dbus`: a checked-in package from introspection XML, a file or a service; codes E0044 and E0045; the goldens
`tests/golden/dbus/`, `run/dbus_generated` with MPRIS, notifications, StatusNotifierItem and dbusmenu; ADR 0102, "Built (#264)").
#265 done (served objects: `own`, `serve`, `owns`, and `kachel dbus --serve` for the serving side of a package; replies
and signals go out in order; the goldens `tests/golden/dbus/serve_*`, `tests/dbus.rs`, `tests/dbus_generated.rs`; ADR
0102, "Built (#265)"; guide `dbus`, "Serving").
#266 built (`kachel/icons`: `find`, `find_in`, `theme` and `set_theme`; the freedesktop lookup is native in
`kachel-ir/src/icons.rs`; the theme of `gtk-4.0/settings.ini` is read with `fs.watch`; `KACHEL_ICON_DIRS` for headless
runs; the goldens `inspect/icons` and `inspect/icons_set_theme_binding`; the guide `icons`; ADR 0106, "Built (#266)",
measured there). Open: pixels as `Image` input (ADR 0106, decision 4).
#267 built (`kachel/notifications`: the service of `org.freedesktop.Notifications` in Kachel, the history, expiry, hold, do not
disturb, the rules and the signals; goldens `run/notifications_*`; `tests/notifications.rs` on a private bus with `notify-send`;
guide `notifications`; ADR 0103, "Built (#267)"; ADR 0107: `time.current`, `time.between` and `time.plus`). Pictures from pixels are built in
#268 (ADR 0106, "Built (#268)").
#276 built (a call that returns an element, and a component body that is an `if`, a `match` or such a call, follow their
state; a `return` in a branch gives the branch's element; golden `inspect/live_calls`; ADR 0108; guide `surfaces`, "What
follows its state").
#269 built (`examples/bar/toasts.kl`: the toasts of the sample bar on the focused output; headless panels are resized in place;
golden `inspect/bar_toasts`, nested niri `the_sample_bar_shows_toasts_on_a_nested_niri`; ADR 0103, "Built (#269)").
#270 built (`examples/bar/history.kl`: the bell with its dot, the history panel, "do not disturb"; `notifications.waiting`; after a
focused node left, Tab goes on from its place, ADR 0101; golden `inspect/bar_history`; the same nested niri test clicks the bell, the
switch and a waiting entry; ADR 0103, "Built (#270)").
#271 built (the tray: `kachel/tray` with the items and the clicks, ADR 0105 "Built (#271)", guide `tray`; `on_right_click`,
`on_middle_click` and `on_wheel` as props (ADR 0109); `examples/bar/tray.kl` in the sample bar with the attention dot and the
tooltip; golden `inspect/bar_tray`; `fake.log match=TEXT`; nested niri `the_sample_bar_shows_the_tray_on_a_nested_niri`).
#272 built (the menus of the tray: `kachel/tray` reads `com.canonical.dbusmenu` (ADR 0105, "Built (#272)"), `icons.png`
makes a picture of a PNG file, the sample bar draws the menus in `examples/bar/menu.kl` (ADR 0105, Part C);
guide `tray`, "The sample bar"; golden `inspect/bar_tray_menu`; nested niri `a_tray_menu_is_used_on_a_nested_niri`).
#273 built (the media players: `kachel/media` lists the MPRIS players with their tracks, places and actions, ADR 0104
"Built (#273)", guide `media`; `examples/bar/media.kl` in the sample bar with the card, a progress line that is dragged
to seek, and drawn symbols; golden `run/media_players`, `inspect/media_position`, `inspect/media_idle`,
`inspect/bar_media`; `tests/media.rs`; nested niri `the_sample_bar_shows_media_on_a_nested_niri`). A plain click on the
progress line seeks nowhere: a gap for #275.
#274 built (the covers of the media players: `crates/kachel-cover` loads `https` pictures into a cache, ADR 0104 "Built
(#274)"; `cover(id)` in `kachel/media`; the card of the sample bar shows the cover at its left; warning W0024; guide
`media`, "The covers"; golden `run/media_players`, `inspect/bar_media`, `explain/w0024`; `crates/kachel-cover/tests/load.rs`).
#275: reviewed (the spec #259, ADR 0102 to 0106, each "Checked in #275" where something was decided) and measured (ADR 0102
"Measured in #275"): the binary grows by 5.6 MB to 40.7 MB; the bar at rest needs 140 MB instead of 104 MB and a usual reload 157 ms
instead of 76 ms, because the bar and its packages hold more Kachel code; CPU at rest stays about 0 %. The goal of ADR 0035 (a reload
under 100 ms) is missed. Fixed: at most 1000 open calls per bus, the icon answers are emptied at 4096, a received descriptor is
`Fd(0)`, a `%` escape with a sign, a drag on the progress line that outlives its track, a panic of `kachel dbus` on a control character
in an argument name; the fake bus answers `Get` and `GetAll` from the declared properties. Known gaps, for later tickets: a plain click
on the progress line of the media card does not seek, a menu of more than 18 rows does not follow the keys, `dbus.on_signal` has no end,
50 new icon names take 6 to 7 ms in a test build (goal 5 ms).
M13 is built, reviewed, measured and accepted by the user (2026-12-29).

## M14 specified
M14 "Launcher and audio" was settled with the user in a grilling session (2026-12-27), spec issue #279. Decisions: the start on the
interpreter with a change to the JIT in place (ADR 0110, #277), `kachel call` (ADR 0111), `kachel/apps` and a fuzzy search for any list (ADR
0112), `kachel/audio` over libpipewire (ADR 0113), `kachel/brightness` and the OSD (ADR 0114), the clipboard history (ADR 0115). The
"Details" of these ADRs are proposed by Claude, for review. The GPU check for #277 was done on the user's niri on 2026-12-27: the unknown
cause of the slow start there is the icon lookup (ADR 0106, "Measured for M14"), and it becomes the first ticket. All further work runs
headless on the server without a GPU; the user checks once at the end. Tickets #280 to #294 and #277 (M14-01 to M14-16, #277 is
M14-03; milestone M14, native "blocked by" dependencies), integration branch `m14-launcher-and-audio`, strictly one after another. If the
prototype #281 says that the change in place is not possible, #277 and #282 wait for the user and the work goes on with #283.
#280 (M14-01) is built: a theme is listed instead of probed, a base without the theme costs 4 calls, and the time to the first frame of
`examples/bar` in the nested niri went from a median of 3099 ms to 539 ms (ADR 0106, "Built (#280)"; the server and the dev profile only).
#281: the prototype says yes, a running shell can change to compiled code in place (ADR 0110, "Answer of the prototype"). Next: #277.
#277 (M14-03) is built: a shell without `--backend` starts on the interpreter and changes to compiled code in place while it runs
(ADR 0110, "Built (#277)"). In the nested niri, on the release builds, `examples/bar` shows its first frame after a median of 475 ms
(the JIT alone: 1336 ms, m13: 1377 ms) and the change after 1992 ms.
#282 (parts A and B) is built: a reload of a default shell starts on the interpreter and changes in place, except when a kept
state reaches a closure (ADR 0110, "Reloads (#282)"). The refused change after a reload is fixed (the cached code's closures were
missing from the table). On release builds, `examples/bar` shows the first frame of a reload after a median of 114 to 135 ms (the
JIT reload before: 229 to 296 ms) and the change after 222 to 318 ms; the goal of 100 ms is not met. Next: #283.
#283 (parts A and B) is built: a program offers functions with `calls.offer` (`kachel/calls`), the inspector has `call` and
`call.list`, and `kachel call TARGET FUNCTION [ARGS]` (with `--list`, `--json`, `--shell`, `--pid`, `--socket`) runs them
(ADR 0111, "Built (#283)"; guide `calls`; SPEC 11.9; tests `crates/kachel-cli/tests/call.rs` and the goldens `inspect/calls`,
`inspect/call_hangs`, `usage/call_*`, `explain/e0049`). A headless `kachel call` takes a median of 6.5 ms (p95 9.8 ms). The demo is
`kachel call bar date` in `examples/bar`. A key
binding of the nested niri calls a function in `tests/nested_niri.rs`.
#284 built (`std/fuzzy`: `search(list, query, texts)` ranks any list by a fuzzy match of its texts, positions per text, the matching
native in `kachel-rt/src/fuzzy.rs`; ADR 0112, "Built (#284)"; guide `fuzzy`; goldens `run/std_fuzzy` and `render/state`). A search of
1,000 entries takes a median of 1.0 to 1.9 ms on the JIT (goal: under 2 ms; the p95 of `fire` is 2.3 ms).
#285 built (`kachel/apps`: the installed programs from the desktop files, read on a thread of their own and kept up to date with
inotify, `KACHEL_APP_DIRS` for a headless run; `list()` a source, `start` and `start_action` actions through `niri.spawn` or D-Bus;
the reading and the Exec rules are pure in `kachel-ir/src/apps`; ADR 0112, "Built (#285)"; guide `apps`; goldens `inspect/apps`,
`inspect/apps_start` and `inspect/icons_headless_none`; `hot_reload` `apps_follow_the_directories_and_keep_the_list_over_a_reload`; the nested niri
`apps_start_opens_a_window_that_outlives_the_shell_on_a_nested_niri`).
#286 built (the launcher of `examples/bar`, `launcher.kl` and `uses/uses.kl`: the installed programs and the open windows,
ranked by the fuzzy match and the uses, opened by `kachel call launcher toggle` from a niri key; ADR 0112, "Built (#286)";
guide `apps`, "A launcher"; golden `inspect/bar_launcher`; the nested niri `a_launcher_opens_on_a_nested_niri`). For it, `in_view`
scrolls an element into view without the focus, also in a panel, and nodes at rest cost less per frame (ADR 0100, "Settled in #286").
#287 built (`kachel/audio`, reading only: outputs, microphones and streams of PipeWire with their volumes and defaults, over
libpipewire on a thread of its own, loaded at the first use; `--fake audio=FILE` with a script, `--real audio`, W0026; ADR 0113,
"Built (#287)"; guide `audio`; goldens `inspect/audio`, `run/audio_fake_bad` and `run/audio_real_fake`; a private PipeWire with virtual
devices for the tests, `scripts/private-pipewire.sh`: `kachel-ir/tests/audio_pipewire.rs` and three tests in `nested_niri.rs`).
#288 built (`kachel/audio` sets volumes, mutes and the default devices; a set value is read back at once, fast sets are joined, and the balance is
kept; the fake logs the actions). ADR 0113, "Built (#288)"; guide `audio`; golden `inspect/audio_actions`. Not testable here: the volume of a real
sound card, which goes over its Route.

#289 built (`examples/bar/sound.kl`: the speaker in the bar, the panel with sliders, devices and programs, the calls `audio raise|lower|mute|
mute_microphone|set`). ADR 0113, "Built (#289)", with what the example had to work around; golden `inspect/bar_sound`; the nested niri test runs
the bar against the private PipeWire.

#290 built (`examples/bar/osd.kl`: volume and microphone, on the focused output, for 1.5 s after a change by anyone; the new prop `click_through` of
`Panel`; the volume keys of niri with `wpctl` in `docs/guides/audio.md`). ADR 0114, "Built (#290)"; golden `inspect/bar_osd` and `inspect/panels`; two
nested niri tests.

#291 built (`kachel/brightness`: the kernel's backlights, followed over uevents, set through logind; `--fake brightness=FILE`, `--real brightness`, W0027; in
the sample bar `kachel call brightness change N` and the OSD's third kind; the niri keys in `docs/guides/brightness.md`). ADR 0114, "Built (#291)"; golden
`inspect/brightness` and `inspect/bar_osd`; `tests/brightness.rs` with a small logind. For the user: a real backlight, by key and changed from outside.

#292 built (`kachel/clipboard`: texts and pictures in memory, over ext or wlr data control, never a password manager's secret; `put`, `remove`, `clear`,
`set_limits`; `--fake clipboard=FILE`, W0028; on a display the inspector hides the content from every answer but that of `call`, and refuses pictures that show it,
E0050). ADR 0115, "Built (#292)"; guide `clipboard`; golden `inspect/clipboard_history`; `tests/clipboard.rs` in the nested niri. For the user: a real password
manager and the clipboard of the real display.

#293 built (the clipboard history of the sample bar: `examples/bar/clip.kl`, opened by `kachel call clipboard toggle`; newest first, a search over the words of
the texts and the sizes of the pictures, Enter or a click puts the chosen entry on the clipboard, Ctrl+D and Ctrl+Shift+D delete; the choice is kept by the entry's
id). ADR 0115, "Built (#293)" (with what the example had to work around); guide `clipboard`, section "A history to choose from"; golden `inspect/bar_clipboard`;
the nested niri test `a_clipboard_history_puts_the_older_copy_back_on_the_nested_niri`. For the user: a niri key opens the copies, and the one chosen is pasted.

#294: reviewed against the spec #279 and measured (ADR 0110, "Measured in #294"): the first frame of the bar comes after 511 ms instead of 1361 ms, a
reload needs 140 to 148 ms instead of 179 to 183 ms (the goal of 100 ms is missed), the bar at rest needs 160 MB instead of 140 MB, and the
binary grows by 1.7 MB to 42.4 MB. Fixed: a real sound card always showed 100 % (reported by the user: a second Props object of the node wiped volume and
mute), cycles of linked directories in `kachel/apps`, W0028 when the clipboard connection ends, previews count in the history's total, the
fuzzy search reads at most 1000 characters of a text, dead audio listeners go, launcher actions with the same title. One headless run showed the
whole bar with the fakes of all services (by hand, not a test). Known gaps: a copy in the moment of a reload can be missing (ADR 0115),
callbacks of open calls are lost at a source reload, W0028 is printed again at each reload, clippy 1.100 reports about 60 places (not cleaned up).
M14 is built, reviewed, measured and accepted by the user (2026-12-29). Next: M15, see below.

## M15 specified
M15 "Complete shell" was settled with the user in a grilling session (2026-12-29), spec issue #296. Decisions: objects on the system bus, later
answers and held descriptors in `kachel/dbus` (ADR 0116), `kachel lock` as a process of its own that only PAM opens (ADR 0117), `kachel/idle` (ADR
0118). Network, Bluetooth, power, the control center and the settings window are Kachel code in `examples/bar`; the plugin system and the
TOML settings are dropped (ADR 0089, "Amended for M15"). Everything automatic (idle stages, lock before a suspend) is off by default. The "Details"
of ADR 0116 to 0118 are proposed by Claude, for review. Tickets #297 to #314 (M15-01 to M15-18, milestone M15, native
"blocked by" dependencies), integration branch `m15-complete-shell`, strictly one after another. Next: #297. The validation shell (SPEC 14) comes after M15.
#306 (sample bar settings), slice 1 is built on `m15-306`: `shell.move_bar` moves a bar to the other edge in place (ADR 0120,
guide `surfaces.md`, golden `inspect/panels` and `run/move_bar_in_derived`). Slice 2 is the settings package
(`examples/bar/settings/settings.kl`: `kachel-bar/settings.json`, read and followed while the bar runs, the last good values kept,
a broken file replaced only on request). Slice 3 is the window (`examples/bar/preferences.kl`, opened by `kachel call settings
toggle` and by the "Settings" button of the control center): the clock, the bar's edge, the toast time and the two battery
levels; the guide is `docs/guides/settings.md`; golden `inspect/bar_settings` and `inspect/bar_settings_broken`.
The example had to work around: names of the top-level files are shared by the whole program (a `show` of the window clashed
with one of the picker), so they are prefixed; a function must not sit in a state (it makes every hot reload slow), so the
package takes the notice as an argument; the bar's own notifications are not there before `notifications.start`, so the
notice of a broken file waits for it (`settings.read()`, then `settings.follow(notify)`); a click outside an open panel closes
it and is consumed, so the bar moves before its panel opens; a toast's column has an 8 px spacer under its card, so a toast at
the bottom edge has no bottom padding.

Done: #297 (branch `m15-297`): `kachel/dbus` serves on the system bus (`serve_on`, `set_property_on`, `emit_on`) and a method
answers later (`LaterMethod`, `answer`, `later` of `serve_on`). Second answers are W0023, a reload answers the open calls
with `Failed`, a fake `call` may go to the system bus without a service. The tests run on private buses and in the fake, and
the golden case `inspect/dbus_serve` covers the system bus, a later answer, a click and a second answer (ADR 0116, "Built (#297)").

Done: #298 (branch `m15-298`): `kachel/dbus` holds a descriptor that a call answered with, and releases it (`hold`, `release`).
A held descriptor is close-on-exec, a reload or the end of the process closes it, a change to compiled code keeps it. The fake
gives an `Fd` of its file a fake descriptor and logs `DbusHoldFd` and `DbusReleaseFd`. The tests run a logind of their own on the
private bus, and the golden case `inspect/dbus_click` holds, releases and logs (ADR 0116, "Built (#298)").

Done: #299 (branch `m15-299`): the sample bar shows the battery (`examples/bar/battery.kl`) and the package `power` (UPower,
the power profiles, logind, and `log_out` through `niri msg action quit`). It warns of a low battery with notifications; the rules
are pure `test`s, the golden cases are `inspect/bar_power` and `test/bar_power`, and `log_out` is a Rust test with a stand-in
`niri`. The guide is `docs/guides/power.md`.

Done: #300 (branch `m15-300`): the sample bar has a control center (`examples/bar/control.kl`, `slider.kl`): a click on its
button opens the battery, two tiles (Do not disturb, Power with the profiles page), the sound and brightness sliders, and the
session actions with a second click for the three that end the session. Escape and Tab work in the panel. The golden cases
are `inspect/bar_control`, `_bare` and `_refused`, the Rust test `the_session_button_log_out_runs_niri_once`, and the nested
niri test `the_control_center_opens_and_closes_on_a_nested_niri`. The guide is `docs/guides/control.md` (ADR 0089, "Built (#300)").

Done: #301 (branch `m15-301`): the sample bar has the network: the package `examples/bar/network` (NetworkManager on the system bus:
the link, the Wi-Fi networks, the saved VPNs, their actions and the problem of the last one), the bar's network button, the Wi-Fi tile
and the network page of the control center. Known networks connect with a click, the "..." line disconnects and forgets, VPNs switch.
The golden cases are `inspect/bar_network`, `_bare` and `_switch`, the run cases `run/bar_network_*` and `test/bar_network` (since #323 `run/network_*`, for the built-in `kachel/network`). Kachel
gained `text_of` and `bytes_of` in `kachel/dbus` (ADR 0089, "Built (#301)"). A compile that the shell waits for (`turn:N`, `ask`) runs at the shell's priority (ADR 0110). The guide is `docs/guides/network.md`. Not in it: joining
new networks (#303).

Done: #302 (branch `m15-302`): a `TextField` with `secret = true` shows one dot per character, and the inspector never shows the
text: it is `<secret text>` in every answer, and `find` finds no part of it (ADR 0119, "Built (#302)"). The golden cases are
`inspect/text_field` (steps typing, find, Ctrl+C), `inspect/text_field_clock` (record), `inspect/text_field_dbus` (a call to a
fake D-Bus service, hidden while the field shows the text), `render/text_field` (the dots in the picture) and the `check/` variants
E0334 (`check/blocks`) and E0301 (`check/element_errors`). The guide is `docs/guides/surfaces.md` and `docs/guides/inspector.md`.

## M1 and M2 done
M2 "First bar" (spec issue #16, tickets #17–#32) is done and merged into `main` (PR #33, integration branch `m2-first-bar`;
M3 works on the integration branch `m3-speed`, based on `main`): units and colors, `std/json` with `serde`, `std/re`, components and
elements (Text, Row, Column, Box, Button) with an error placeholder, fine-grained signals (`state`, `derived`,
bindings), a calloop event loop with sources and fake time, `std/time`, `std/proc`, `kachel/niri` (fake and socket
backends), `kachel/shell` (`shell.bar`, `shell.each_output`), `kachel render`, `kachel run --headless --snapshot`, the
inspector socket and `kachel inspect`, a Wayland layer-shell backend, and hot reload. The sample bar is
`examples/bar/` (golden `tests/golden/inspect/sample_bar`). The user ran a bar on real niri: one bar per output,
clicks focus workspaces, 0.0 % CPU and 18 MB idle, monitor hotplug, sharp at scale 2. The Wayland backend is also
tested automatically against headless sway (`crates/kachel-cli/tests/wayland_sway.rs`; sway and grim are in the
devshell). A final review fixed 16 defects (released signal cells, cancelled timers, process groups and bounded line
sources, zero sizes, failed scopes, fractional scale, inspector timeouts and limits, ...). `docs/LANGUAGE.md` covers
M1 and M2 in 998 lines. Known gaps are listed in the closing comments of #16 and its tickets.
- ADRs 0018–0034 were proposed by Claude during M2 and accepted by the user, except 0033 (a draft for M4).
- ADRs 0035–0038 were decided by the user for M3 and later (see below).

M1 (issue #1, tickets #2–#15):
M1 (the language without UI, issue #1, tickets #2–#15) is done on the integration branch `m1-language`: lexer,
parser with recovery, HM inference with rows and constraints, packages, enums and exhaustive match, annotations and
`kachel annotate`, arrays/maps/`for`, `try`/pipes/panics, `kachel test`, the M1 standard library, `kachel query`,
and `docs/LANGUAGE.md` (952 lines, every block checked). A final review of the branch fixed ten defects
(parser recovery, pipes on parenthesised calls, E0317 ordering, E0206 for captured `let`, per-file `local` items,
unresolved variant patterns, E0005 for unreadable files, full-range `for`, `str.repeat` limits); deferred findings
are listed in the closing comment of #1. The test suite is `nix develop -c cargo test` (golden tests
at the CLI seam under `tests/golden/`, LANGUAGE.md blocks, annotate round trip, registry coverage). A sample program
lives in `tests/golden/run/sample_shell/`.
- `docs/SPEC.md`: normative for M1, M2 and M3, provisional for later milestones.
- `docs/adr/`: 0001–0010 accepted by the user; 0011–0017 proposed by Claude during M1, accepted by the user:
  0011 closures cannot assign to captures, 0012 package loading details, 0013 `(`/`[` at line start never continue
  a call, 0014 enum and match details, 0015 constraint details (float order), 0016 annotations and `annotate`,
  0017 standard library (`sum`/`sum_float`, `option.or_else`).
- `GLOSSARY.md`: domain terms (service, source, action, binding, package, ...).
- Tracker: GitHub Issues in `couchpotato007/kachel` (`docs/agents/issue-tracker.md`). Known gaps of M1 are listed in
  the closing comments of #2–#15.
- `.scratch/` (German): name ideas, discussion notes, research on Noctalia and Dux.

## Decided by the user
See ADRs 0001–0010. In short: name Kachel (`.kl`, binary `kachel`); Rust and a Nix flake; vertical slice with an
interpreter first, Cranelift JIT later, no AOT; RC with Perceus reuse; HM with structural records, a closed set of
constraints and optional annotations; Lua look with `|>`; packages are directories with `pub` / package / `local`;
services in Rust plus primitives for user services and CLI wrappers, no FFI, no async; signals and components, no
effect system; agent tools in every milestone.

## Details fixed by Claude while writing the spec
Reviewed and accepted by the user (2026-12-19). They are recorded in `docs/SPEC.md` and the ADRs. Arithmetic with
units and single-line strings are on the list of the validation shell (SPEC 14).

## M4 specified
M4 "Styles and GPU" was settled with the user in a grilling session (2026-12-20): spec issue #87, tickets #88–#100
(M4-01 to M4-13, milestone M4, native "blocked by" dependencies), integration branch `m4-styles-gpu` from `main`.
Decisions: ADR 0033 accepted (`kachel/style` imported as `s`, Tailwind v4 names, v3 palette, 4px scale, modifiers
`hover`/`pressed`, `Row`/`Column` stay the flex containers, old style props removed), ADR 0037 amendment (renderer spike,
tiny-skia only as a cross-check during the switch, 1 LSB fallback, idle budget under 40 MB), SPEC 11.4 (inspector
`pointer`) and 11.5 (`find` and revisions with MCP in M5). ADRs 0039–0059 and the Claude details of 0035, 0036 and 0050
were accepted by the user in the same session. Research on the rune UI framework: `.scratch/recherche.md`.
Progress on `m4-styles-gpu` (strictly one ticket after another; work orders in `/home/dev/.cache/kachel-m4-notes/`):
- #89 (M4-02) done: `rustfmt.toml` (width 120) enforced by `tests/fmt.rs`; codes E0022-E0026, W0012, W0013 for the bare
  stderr messages, with a guard test in `tests/registry.rs`; the two CLI `unreachable!` became E0026; runnable
  LANGUAGE.md examples for `time.after`, `proc.spawn`, `kachel/niri` (harness attribute `fake=NAME`); LANGUAGE.md budget
  1200 lines, enforced (ADR 0059 amendment).
- #101 (M4-02b, added at the user's suggestion) done, ADR 0061 (proposed): `kachel doc [PKG[.NAME]] [--json]`, E0027;
  every pub item of the embedded packages has a doc comment, examples in them run on both backends
  (`tests/doc_examples.rs`); LANGUAGE.md points to `kachel doc` and is back under 1000 lines (996).
- #88 (M4-01) done: ADR 0060 (proposed): own wgpu SDF pipeline with glyphon; lavapipe byte-identical across runs, so
  PNG goldens stay exact; vello needed ~256 MB VmRSS against ~57 MB. Lavapipe pinned in the flake
  (`KACHEL_LAVAPIPE_ICD`, `LD_LIBRARY_PATH`; devshell +2.8 GB). Open: idle VmRSS on real niri (M4-11).
- #90 (M4-03) done: `kachel_sema::elements` is the one prop table (names, types, defaults) for sema and lowering; the UI
  still reads props by name, pinned against the table by a unit test (M4-04 rewrites that part for `style`).
- #91 (M4-04) done, ADR 0062 (proposed): `kachel/style` (`Style` is a Kachel enum read by tag, pinned by a test against
  `kachel-ui/src/style.rs`), spacing utilities on the 4px scale and `_px`, `bg`/`fg`, Tailwind v3.4.17 palette (generated),
  E0514; `style` on every element; scene JSON `style` (with `overridden`) and `computed`. Lets of embedded packages are
  initialized only when reached (mono), so programs without styles compile as before. LANGUAGE.md budget 1100 (ADR 0061).
- #92 (M4-05) done: `justify_*`, `items_*`, `grow`/`shrink` and `_0` forms, sizes `w h min_* max_*`; containers show
  `direction`, `gap`, `justify`, `items` in the scene JSON; old PNGs unchanged. Found: `bg` is painted only on Box and
  Button (fixed in #93).
- #93 (M4-06) done: borders (px widths, sides, `border_color`, default = text color), `rounded_*` (v4 values), `text_*`,
  `font_*` (DejaVu Sans Bold 2.37 bundled; >= 600 is bold), `opacity(n)` with E0515; inheritance of `fg`, text size and
  font weight with `computed.inherited`. Also fixed: `bg` on every element, bless writes `exit` only when needed, a
  clippy lint. Found: render cases without an `artifacts` file never compare their PNG (fixed in #94).
- #94 (M4-07) done: the old style props are gone (only `text`, `active`, `on_click`, `style`, `width`, `height`
  remain; an old prop is E0306); Button has no built-in look; root defaults white/14px/400. Every example, golden,
  LANGUAGE.md block and SPEC example uses `style`; all 47 PNG goldens stayed byte-identical except the sample bar,
  whose root is now a Row with `s.justify_between` (clock on the right). A golden check requires an `artifacts` file
  for every render case that writes files.
- #95 (M4-08) done: `s.hover([...])`, `s.pressed([...])`; hover/pressed state per surface session; inspector
  `pointer {surface, x, y | node, action}` (ADR 0031 amendment); scene nodes carry `hovered`/`pressed`; sample bar
  hover on workspace buttons. Found: the sample bar golden had recorded a failed click since #94 (fixed; guarded in #96).
- User check on real niri (2026-12-20, at 56e8fa6, CPU renderer): sample bar idle VmRSS 19.5 MB, 0.0 % CPU idle, clicks
  and hot reload work.
- #96 (M4-09) implemented: `wl_pointer` enter/motion/leave/left button feed the same session path as `pointer`
  (ADR 0032 amendment), tested on headless sway; golden `steps` lines that must fail start with `! `. User check on
  niri (0b20c2c): hover, leave and click work; VmRSS 18.8 MB, CPU at most 0.6 % while moving the pointer, 0.0 % idle.
- #102 (M4-11b, added at the user's request): paint-only frames and a text measurement cache, after #98; incremental
  layout and damage rectangles are noted for M5 (SPEC 13).
- #97 (M4-10) done: `Painter` records a `DrawList`; `cpu::render` (tiny-skia) and `gpu::Gpu` (wgpu SDF quads + glyphon,
  `ColorMode::Web`) draw it; `KACHEL_RENDERER=cpu|gpu` (default cpu until M4-12), E0024 for unknown values, E0028 "no
  usable GPU adapter" (golden `render/gpu_no_adapter`). Every PNG case is cross-checked on lavapipe (48 per channel,
  1.0 % of pixels) and is byte-identical across two GPU runs. Five cases are in `tests/golden/gpu_known_differences.txt`
  (CPU corners are quadratic, not circular; a text rasterization difference whose cause is still open); the list is
  deleted in #99. Suite 3m45s. Fixed along the way: GPU text baseline (truncate vs round), the thread-local GPU aborting
  at thread exit.
- #98 (M4-11) implemented, ADR 0063 (proposed): backends get the `DrawList`, frames for `screenshot`/`--snapshot` are
  rendered on demand (the headless backend no longer renders); with `KACHEL_RENDERER=gpu` each bar presents through a
  `wgpu::Surface` (libwayland via `client_system`, Fifo, Bgra8Unorm/Rgba8Unorm, premultiplied alpha), the shm path stays
  for cpu. `KACHEL_RENDERER` is checked before compiling (`render`, `run`). Headless sway passes on both renderers and
  both backends; idle shells draw no frame (`an_idle_shell_draws_no_frame_as_ten_seconds_pass`). Idle on headless sway
  (release, `scripts/idle-memory.sh BIN 2 wayland`): cpu 17.7 MB, gpu on lavapipe 72-75 MB, 0.0-0.1 % CPU. Open: the
  user's measurement on niri with a real GPU (budget 40 MB).
- #102 (M4-11b) implemented, ADR 0064 (proposed): `Computed::layout_eq` (exhaustive; paint fields are background,
  color, border_color, radius, opacity) lets a frame with the same tree shape and layout values copy the previous bounds
  instead of running taffy; `--json tree` shows `layout: full|reused` per surface (golden `inspect/layout_reuse`);
  text measurements are cached per Shell (`kachel_render::Measure`, 4096 entries). Hover frame of the sample bar
  (release, median of 50): 29.3 µs reused, 37.7 µs full. Open: the user's CPU check on niri (at most 0.6 % moving).
- #99 (M4-12) done: tiny-skia, the CPU paint path, `KACHEL_RENDERER`, the shm path on Wayland, the cross-check and the
  renderer spike test are gone (no tiny-skia or taffy in `kachel-render`'s tree); PNG encoding uses `png` directly. All
  45 PNG goldens were re-blessed once from wgpu on lavapipe (commit 321a468; corners now circular, glyph edges slightly
  lighter); scene goldens unchanged. Tests that start `kachel` set `VK_ICD_FILENAMES` from `KACHEL_LAVAPIPE_ICD`.
  Suite 4m47s -> 3m06s; stripped release binary 26.2 MB -> 25.9 MB; headless idle VmRSS of the sample bar 13.1 MB (JIT),
  13.9 MB (interpreter).
- #100 (M4-13) done: a read-only review of the branch (Haiku, `/home/dev/.cache/kachel-m4-notes/review-m4.md`) found
  that a frame the GPU cannot draw panicked (`--size 10x10 --scale 0.01`, a side over the device limit, text over the
  glyph atlas): now E0029 with goldens `render/frame_too_small`, `render/frame_too_large`; stale CPU-path comments
  reworded; golden `render/layout_box` covers `m mx my mr mb shrink border_r`, the last utilities no golden used.
  LANGUAGE.md: themes are packages of constants, the margin list, E0029 (1047 lines). Release numbers (lavapipe,
  headless): sample bar compile JIT 30.5 ms, interpreter 16.8 ms (median of 5); reload of `bar.kl` JIT 28 ms,
  interpreter 18 ms; idle VmRSS JIT 13.9 MB, interpreter 14.9 MB. Known gaps are in the comment on #87.
- Follow-ups after the user's first run on niri with a real GPU (Intel Iris Xe, 2026-12-21): outside the devshell
  libwayland could not be loaded and was reported as E0016; now E0030 (ADR 0065), and `nix build .#kachel` gives a
  binary whose run path finds libvulkan, libwayland and libxkbcommon. The bar idled at 61.8 MB VmRSS / 59.7 MB PSS,
  because the Vulkan loader loads lavapipe (with libLLVM, 22 MB) and dzn beside the Intel driver; with only the Intel
  driver 34.1 MB. Now a run on a display hides the software drivers unless a `VK_*` driver variable is set (ADR 0066,
  hint on E0028). The startup memory release runs again after the first presented frame (ADR 0058 amendment; on
  lavapipe the resident executable text drops 10.2 -> 6.4 MB). Found along the way: a bar whose frames the GPU cannot
  draw stayed open without a frame or a message; the first such error now ends the run (ADR 0063 amendment).
- The hidden software drivers still left libLLVM mapped (another Mesa driver pulled it in and cannot unload it), so
  kachel now selects the Vulkan driver by the render node's kernel driver (`i915` -> `*intel*`, ADR 0066 amendment).
  User's measurement on niri at d9e15e0: **32.2 MB VmRSS / 27.4 MB PSS idle, 0.0 % CPU**, 0.4-0.8 % while moving the
  pointer (accepted). #98 and #102 are closed.
- **M4 is done**: PR #103 merged into `main` (2026-12-21). #104 (fix-104-pageout, PR #105): the startup release also
  pages out the executable's clean `r--p` mappings; the user's idle VmRSS on niri is 23.8 MB with a user-owned binary.
  A binary in the Nix store (`nix build .#kachel`) stays at about 40 MB: the kernel does not page out files the process
  cannot write; those pages are reclaimable cache (ADR 0058 amendment, accepted by the user).

## M5 specified
M5 "Motion and panels" was settled with the user in a grilling session (2026-12-21): spec issue #106 (milestone M5),
tickets #107–#127 (M5-00 to M5-20, native "blocked by" dependencies); integration branch `m5-motion-panels` from `main`. `kachel serve`, the LSP and theming from
the wallpaper moved to a new M6 "Editor and theming"; later milestones moved by one (SPEC 13). Decisions: guides in
`kachel doc` first (LANGUAGE.md down to 800 lines), one frame clock, style transitions plus `spring`/`tween`,
`starting`/`exiting`, `translate`/`scale`, shadows, linear gradients, `self_*`, `flex_wrap`, keyboard without a text
field, `on_hover`, `Popup`, `shell.panel`, inspector `find`/`id`/revisions/`key`/`clock`/`wait`/`logs`/`reload`,
`kachel mcp`, Reduce Motion; incremental frames only if the demo panel's 60 Hz slide takes over 2 ms a frame or 5 % CPU.
New glossary terms: animated binding, frame clock, panel, popup, revision, transition.
Progress on `m5-motion-panels` (strictly one ticket after another; work orders in `/home/dev/.cache/kachel-m5-notes/`):
- #107 (M5-00) done: `kachel doc guides`, `kachel doc guide NAME [--json]`, E0031; guides in `docs/guides/` (styles,
  motion, surfaces, services, inspector, tools) embedded in the binary, their blocks checked on both backends;
  LANGUAGE.md 790 lines (budget 800, ADR 0061 amendment).
- #108 (M5-01) done, ADR 0067 (proposed): `transition_colors`, `duration_*`, `ease_*`; OKLab transitions per node path
  (`kachel-ui/src/motion.rs`); a 16 ms fake-time frame tick only while animating; scene `animations`; inspector
  `time.advance ms=|settle=true` (E0032), steps `advance`/`settle`; `render --at`/`--settle`; golden steps cases run on
  both backends. `motion` guide written.
- #109 (M5-02) done: on Wayland the frame callbacks are the frame clock (`BackendEvent::Frame`, `paces_frames`, ADR 0032
  amendment); motion uses the monotonic `Runtime::frame_time_ms`. Headless sway: a 300 ms fade draws ~20 frames, then none.
- #110 (M5-03) done, ADR 0068 (proposed): `kachel/motion` with `spring`/`tween` (identity in code; sites checked by
  E0327, lowered to hidden `$spring:`/`$tween:` props), analytic springs and tweens per field before the layout.
- #111 (M5-04) done, ADR 0033 amendment: `translate_*`, `scale_*` (paint-only, painted bounds for paint and hit testing),
  groups `transition`/`_opacity`/`_transform`/`_all`/`_none`, `delay_*`.
- #112 (M5-05) done, ADR 0069 (proposed): stable node idents; `starting`/`exiting` with ghosts that keep their place and
  take no input; keyed `for` items keep their identity.
- #113 (M5-06) done, ADR 0070 (proposed): Tailwind v4 shadows (erf blur on the GPU), linear gradients in OKLab,
  `transition_shadow`.
- #114 (M5-07) done: `self_*`, `flex_wrap` (ADR 0033 amendment).
- #115 (M5-08) done, ADR 0071 (proposed): `on_key` with focus by click and bubbling; inspector `key`, E0033.
- #117 (M5-10) done: `on_hover` (ADR 0033 amendment). #116 (keyboard on Wayland) moves after #120: bars take no keyboard
  focus, so its sway test needs a panel.
- #118 (M5-11) done, ADR 0072 (proposed): `Popup` headless (positioner with flip and slide, `popup-N` surfaces, grabs
  only with `on_dismiss`, outside click and Escape). Wayland popups follow in #119 (W0014 until then).
- #120 (M5-13) done, ADR 0073 (proposed): panels are the `Panel` element (not `shell.panel`), layer surfaces on Wayland.
- #116 (M5-09) done: keys on Wayland (xkbcommon), focus per panel mode; the release build embeds the guides again.
- #119 (M5-12) done (ADR 0032 and 0072 amendments): popups are xdg_popups of the layer surface (or the outer popup),
  placed by xdg_positioner; the gap is part of the anchor rectangle (sway keeps an offset on a flip), the compositor's
  position (configure) is what the inspector reports, grabs with the serial of the last press or key, popup_done runs the
  shared dismissal, reposition on xdg_wm_base v3. Sway gives a popup of a layer surface no keyboard focus, so backend keys
  go to the newest grabbing popup of the focused surface. Sway test: flip above a bottom bar, keys in a popup of an
  Exclusive panel, dismissal by a desktop click and by a bar click. Work orders for #121, #122, #124 are written.
- #121 (M5-14) done (ADR 0031 amendment): `id` on every element, W0015 for duplicates (check and runtime), inspector `find`,
  `revision` in `tree`/`find` and E0034 for a stale action. The revision counts changes of the tree's structure, not state
  writes: a ticking clock would make every revision stale. The sample bar has the ids `clock` and `ws-N`.
- #122 (M5-15) done (ADR 0031 amendment): inspector `clock.advance` (was `time.advance`), `wait` (E0035), `logs` (ring of
  1000 lines), `reload`. The inspector lives across a reload: same socket, requests and parked waits carried on, revision
  + 1; a reload to a program without a surface therefore keeps the run alive.
- #124 (M5-17) done (ADR 0068 amendment): `KACHEL_REDUCED_MOTION=1`, read once at the start: colours and opacity run, every
  other field jumps, elements with a moving `starting`/`exiting` fade in place in 150 ms; scene key `reduced_motion`.
- #123 (M5-16) done, ADR 0074 (proposed): `kachel mcp`, an MCP server over stdio with one tool per inspector method; attached
  to a running shell (looked up at every call) or `--headless PATH` (a child process that ends with the server). Written by
  hand, both protocol eras. `reload` answers `ms` and `compiled` as null; `reload.status` has them.
- #125 (M5-18) done, checked by the user on niri: `on_dismiss` on `Panel` (ADR 0073 amendment), the calendar
  panel of the sample bar, and a fix: popups and panels never showed their `starting`, `exiting` and transitions, as their
  layout folded the styles over the shown values; each now runs its own motion.
- #126 (M5-19) done, ADR 0075 (decided by the user): `KACHEL_FRAME_LOG=FILE` (W0016) and `scripts/panel-motion.sh BIN [headless|wayland]`; popups and
  panels reuse the layout of a paint-only frame (ADR 0064 amendment). Calendar slide, headless, release, N100: median
  1.29 ms CPU a frame (1.61 ms before the reuse), p95 1.7 ms. The panel's own layout is about 0.02 ms of it; the
  passes that fold the styles and step the motion of both trees about 0.65 ms; the panel's content is folded in both.
  On niri (user): 2.2 ms a frame, 11.6 % CPU, over both thresholds, but not because of the layout: incremental taffy and
  damage rectangles are deferred, and #128 (M5-19b) makes the frames of popups and panels cheaper.
- #128 (M5-19b) done (ADR 0075 amendment): a surface whose draw list did not change is not presented; `present_us` and `presented`
  in the frame log. Headless 1.29 -> 1.25 ms a frame; in the sample bar no present is saved, as its date glides with the
  calendar. Not measured on niri (the user's runs used an older binary); the user leaves the topic for later.
- #127 (M5-20) done: read-only review (Haiku, `/home/dev/.cache/kachel-m5-notes/review-m5.md`), checked by Claude. Fixed: `spring`
  and `tween` on gradient stops jumped; on `s.shadow_color` they are E0327 now (ADR 0068); closed surfaces left entries in the
  shell; W0014 reworded; goldens for the panel on the focused output, `self_auto`, `flex_nowrap` and a panel's width spring.
  Suite 617 passed, 0 failed, 8 ignored.
- The flake builds the `kachel` package with crane (ADR 0065 amendment, the user); built by the user.
- **M5 is done**: checked by the user on niri and merged into `main` (2026-12-22). Open: the review of ADRs 0067-0074 by the user.
  Known gaps are in the comments on #106.
- Sample bar demos (the user tests each ticket on niri): workspace buttons fade on hover, press in (`scale_95`); the focused
  one springs wider; a click on the clock slides the date in and out; the bar has a gradient, the focused workspace a shadow;
  hovering the clock shows the seconds and a tooltip with the long date; the clock click also opens a calendar at the top
  right, which Escape, a click elsewhere or a second click on the clock closes.

## M7 in progress
- #166 (M7-01) done: the details of the thread, shaders, effects, images, fonts, the scene JSON and the planned codes E0336-E0340 and
  W0017-W0019 are in ADR 0078 and 0079, as proposed points for the user's review; SPEC 10.8; four glossary terms.

## Test overhaul
Spec issue #150, tickets #152-#162, integration branch `test-overhaul`: the golden suite is cut by theme (ADR 0080). 655 cases became
343; `render/`, `inspect/` and `run/` went from 354 to 147, `check/` from 187 to 82. A case checks named values with `expect`; the
harness refuses a whole scene outside a `*_format` case and runs every case on both backends. `docs/test-overhaul/` maps every old
case to the one that covers it now and compares the line coverage: no line is lost. Found on the way and
fixed after it: #163 (a state written in a binding crashed the renderer in a nested component; the log of made signals grew for as
long as a shell ran).

## M6 implemented
M6 "Look and motion" was settled with the user in a grilling session (2026-12-22): spec issue #130, tickets #131-#147 (M6-00 to
M6-14, the migration M6-09 split into a, b and c; milestone M6, native "blocked by" dependencies), integration branch
`m6-look-and-motion` from `main`.
Decisions of the user: named properties and paint stacks instead of the Tailwind utilities (ADR 0076, supersedes 0033), motion at
the value with `~` (ADR 0077), a retained render tree in M6 and its own thread in M7 (ADR 0078), custom WGSL shaders, images and
fonts in M7 "Freedom" (ADR 0079). `kachel/style`, `kachel/motion` and `Button` go away. "Editor and theming" became M8 (M9 since the M8 session), the later
milestones moved by two (SPEC 13). The "Details" sections of ADR 0076-0078 are proposed by Claude, for review. The
code, LANGUAGE.md and the guides use the new form since #140 and #141; the slide's budget for M6 is 7 % CPU (the user, ADR 0078).
Progress on `m6-look-and-motion` (strictly one ticket after another; PR #148, merged; work orders in `.agent-notes/`, untracked):
- #131 (M6-00) done: on niri a slide frame is 1.62 ms, 0.93 ms of it presents; the user keeps 5 % CPU for a slide that moves
  one surface (ADR 0078), so the sample bar's date stops gliding with the calendar in #144.
- #132 (M6-01) done: `on_click`, `padding`, `radius`, `paint = [Fill(c)]` on `Row`/`Column`/`Box`, prelude `Paint`, E0328
  (`style` beside a named look property, until M6-10), E0306 names the closest prop.
- Tests are faster (9666f32): golden cases in parallel, dependencies at opt-level 2, mold; whole suite about 100 s on 8 cores.
- #149 (inserted before #134, at the user's request) done: golden cases check named values with `expect` files (ADR 0080); `render/scene_format` is the one full scene snapshot.
- #142 (M6-11) done in four steps: the look of a node is plain data (`Look`), the program's values are kept apart as `Facts`, `RenderTree` owns nodes, layout, motion,
  pointer and focus of a surface, and the program hands over the shape of the tree and the data of the changed nodes only (`Handed`). The frame log shows the touched `nodes`.
  Headless slide frame of the calendar: 0.76 ms before, 0.56 ms after (median, release).
- #143 (M6-12) done: hover, press, focus and running motions are drawn from the render tree without the program (`Motion::advance`, the three reasons
  for a frame in ADR 0078). Headless slide frame of the calendar: 0.75 ms before M6-11, 0.024 ms now (median, release).
- #144 (M6-13) done: the sample bar has a badge (`place`) and a still date, a sliding panel presents one surface, the renderer keeps shaped texts
  between frames and puts the quads of a frame into one buffer. On niri the slide takes 6.5 % CPU (12.5 % before M6-11); the user set the budget for M6
  to 7 % (ADR 0078). Idle 0.0 %, 26 MB.
- #145 (M6-14) done: read-only review by three Haiku agents (language, runtime, documents), checked by Claude. Fixed: the `paint` of an
  `exiting` block was not shown on a panel or popup (goldens `lifecycle_panel`, `lifecycle_popup`); outdated places in the documents.
  Known gaps are in a comment on #130.
- #141 (M6-10) done in four steps: `Button`, `style`, `kachel/style`, `kachel/motion`, the folding of utilities and the transitions are removed;
  retired codes E0328, E0514, E0515, W0008. Sample bar (release, medians, before -> after): compile JIT 66.9 -> 46.2 ms, interpreter 22.9 -> 7.3 ms;
  reload JIT 28.5 -> 28 ms, interpreter 22.5 -> 7 ms; stripped binary 26.8 -> 26.5 MB.
- #147 (M6-09c) done: the golden programs of `inspect` and `mcp` and the programs in the Rust tests use the new form; the motion cases
  show the same values at the same times. Found and fixed on the way: a paint stack's `progress` in the scene was the eased value.
- #146 (M6-09b) done: 49 golden programs of `render`, `shell` and `check` use the new form, all node bounds unchanged; 5 PNGs differ
  (sub-pixel text, and Reduce Motion cross-fades a stack). The cases that test the old form stay until #141 (listed in the ticket).
- #140 (M6-09a) done: `kachel/palette`; `Text` takes the box properties (padding, paint, `on_click`, ...); the sample bar, the
  guides, LANGUAGE.md (800 of 800 lines) and SPEC use the new form. A `Text` starts at its rounded box where `Button` centred
  its label exactly, so digits in the bar's PNGs moved by less than a pixel.
- #139 (M6-08) done: `starting`/`exiting` blocks (E0334 nested), their motion (block `~`, else the property's, else `Ease(150ms)`), returning from a ghost, paint stacks in them; Reduce Motion cross-fades stacks.
- #138 (M6-07) done: `~` in `hover`/`pressed` blocks, stacks glide or cross-fade (`paint_shown`, `paint_run`), `~` on a paint's argument (`PAINT_ARGS`, `animations` paths `paint[0].color`).
- #137 (M6-06) done: the operator `~` (prelude `Motion`, E0327 elsewhere, E0335), driven by the M5 runs with delays.
- #136 (M6-05) done: `hover`/`pressed` blocks (E0333, E0334), applied as effective props; scene `modifiers`.
- #135 (M6-04) done: `Gradient` (any number of stops), `Border*`, `Shadow` with options defaults (E0332), prelude `Direction`.
- #134 (M6-03) done: `color`, `size`, `weight` inherited (`fold` takes the fields named props write), `opacity`, `translate_*`, `scale`, E0331.
- #133 (M6-02) done in four steps: spacing (E0329), sizes and flex (`PropTy::Int`), `place`/`x`/`y` (E0330), named props on `Popup` and `Panel`.

## M3 done
M3 "Speed" is done on `m3-speed` (spec #34, tickets #51–#84; #85, the 2× speed goal, is later). Details below under "M3 progress".

## M3 specified
M3 "Speed" was settled with the user in a grilling session (2026-12-19): spec issue #34, tickets #51–#74 (milestone
M3, native "blocked by" dependencies). Decisions: ADR 0035 (the JIT: whole language, monomorphization with an
instance cache, Perceus in stages, identical panics, guaranteed tail calls, stack limit, overflow checks always on, no
disk cache, hot reload with reference-counted code), ADR 0036 (one runtime value layout `kachel-rt` for both
backends), ADR 0037 (from M4: wgpu only, headless on lavapipe; supersedes ADR 0018), ADR 0038 (headless first), and an
amendment to ADR 0003 (the interpreter stays only as the oracle). SPEC sections 2, 7, 10.5, 11.3 and 13 were updated:
the old M4 is split into M4 "Styles and GPU" and M5 "Motion and panels"; later milestones moved by one.

## M3 progress
1. ADRs 0011–0032 and 0034 were reviewed and accepted by the user (2026-12-19), with amendments to 0013 (`-` at line
   start), 0017 (`option.or_else` takes a function), 0028 (destructuring `for` items are signals) and 0034 (state kept
   by value across a reload). Their follow-up tickets are under #34. ADR 0033 stays a draft until the M4 spec.
2. M3 progress on `m3-speed` (strictly one ticket after another):
   - #51 tracer bullet: `kachel-jit` compiles the integer subset with Cranelift (ADR 0039); golden cases run on both
     backends, `tests/golden/jit_unsupported.txt` lists what the JIT does not pass yet.
   - #52 `--backend=both` and E0018 (ADR 0040); #53 `kachel dump --stage=clif`, E0019/E0020 (ADR 0041).
   - #54–#59 `kachel-rt` (ADR 0036, sections M3-04 to M3-09): one value layout for natives, services, signals, the UI
     tree, the inspector and the interpreter; the interpreter's `Value` is gone. The interpreter gets concrete types
     from a substitution per call frame. Idle RSS of the sample bar is 3 % above the pre-M3-04 value (carried to #73).
   - #60 tail calls in both backends (ADR 0042); #61–#66 the JIT covers the whole M1 language (ADRs 0043–0048).
   - #69 components, signals and `kachel render --backend` on the JIT (ADR 0049: `Evaluator` trait, `JitEvaluator`,
     shared `kachel_ir::nodes`, one thread per runtime); #70 the rest of M2 on the JIT (ADR 0051: re, json, services
     through shared `kachel_ir::services`, `kachel run` through a session, `--backend=both` on shells, the integration
     tests on both backends; components are instantiated per use site). #81 (M3-28) polymorphic recursion runs in the
     interpreter, called from the JIT (ADR 0050 amendment, user decision). #82 `annotate` on components (ADR 0052).
   - #71 hot reload on the JIT (ADR 0053): fakes go on across generations, state handed over by value with a type
     fingerprint, one `JitCache` per run, compiled code in reference-counted `CodeUnit`s that pinned closures keep
     alive. Reload of the sample bar: JIT 64 ms, interpreter 18 ms. Clippy 1.100 lints cleaned up.
   - #67 Perceus (ADR 0054): RC plan per instance (`kachel-jit/src/rc.rs`): moves at last uses, borrowed reads and
     parameters (per SCC, with a tail-call rule), in-place `{p with}` and constructor reuse in `match`;
     `kachel dump --stage=low`; the golden suite runs with `KACHEL_LEAK_CHECK=1` on both backends.
   - #68 random program generator (ADR 0055): `crates/kachel-cli/tests/random_programs.rs`, 64 seeds in the default
     suite, `KACHEL_RANDOM_SEEDS=N` on demand (10 000 seeds pass in release). It found two leaks, both fixed with goldens.
   - #72 `kachel bench` (ADR 0056, E0021), `bench/{fib,nbody,arrays}` with C references; on-demand comparison
     `cargo test --release -p kachel-cli --test bench_compare -- --ignored --nocapture`. First numbers (2026-12-20,
     release, medians): fib(36) JIT 146 ms / C 35 ms (4.2×); n-body JIT 224 ms / C 1.4 ms (158×); arrays JIT 207 ms /
     C 2.1 ms (97×); the interpreter is 550–1030× C. Sample bar compile: JIT 17 ms, interpreter 4 ms. Input for #73.
   - #76 (`-` at line start, negative literal patterns), #77 (`option.or_else` takes a function), #78 (destructuring
     `for` items are derived values of the item's cell) are done.
   - #73 first round (ADR 0057): inline array writes and record stores. Release medians, JIT / C: arrays 4.2×, fib
     3.8×, n-body 4.9× (benchmarks rescaled to 80–90 ms of C). Bar compile 17 ms, reload 64 ms (both asserted with a
     10× margin). The 2× goal moved to #83 (M3-29, profiling with `perf`), idle memory to #84 (M3-30).
   - #83: `perf` in the devshell, `KACHEL_PERF_MAP=1`, `KACHEL_CODE_DUMP=DIR` (ADR 0057). The user loosened the M3 speed
     goal (ADR 0035 amendment): n-body and arrays at most 6× of C `-O2` (now 5.1× and 4.1×), fib at most 2× of C `-O1`
     (now 1.76×). The 2× goal for n-body and arrays is #85 (later, not M3).
   - #84 (ADR 0058): after a JIT shell starts, `kachel` pages out its own text and trims malloc; idle VmRSS of the
     sample bar: JIT 14.8 MB, interpreter 15.3 MB (`scripts/idle-memory.sh`).
   - #74 (ADR 0059): the JIT is the default; without `--backend`, a JIT refusal falls back to the interpreter with
     W0011 (per shell generation, tested both ways in `hot_reload.rs`); every golden case is also compiled for aarch64
     (`KACHEL_JIT_CROSS_CHECK`, set by the golden harness; nothing runs on aarch64); LANGUAGE.md is 990 lines. A final
     review (mechanical, Haiku; `/home/dev/.cache/kachel-m3-notes/review-m3.md`) led to 74-E: SAFETY comments, dead code,
     `Child::Each.in_place` removed, CLIF text built only for `dump`.
   - `tests/golden/jit_unsupported.txt` and the LANGUAGE.md `JIT_SKIPPED` list are empty: every golden case runs on
     both backends.
   - **M3 is done** (#34 closed, 2026-12-20). Known gaps are in the closing comment of #34. `m3-speed` is merged into `main`
     (PR #86).
   - Tests started from a niri or Wayland session: every CLI test removes `NIRI_SOCKET` and `WAYLAND_DISPLAY`
     (`tests/common::kachel()`), as the golden harness does.
   - Work orders and measurements outside the repo: `/home/dev/.cache/kachel-m3-notes/`.
3. Small follow-ups from M2: runnable LANGUAGE.md examples for `std/proc`, `time.after` and `kachel/niri`
   (main-axis alignment and spacers moved into M4).

## Open questions
See `docs/SPEC.md` section 14.

Done: #303 (branch `m15-303`): joining a new network. `network.join(name, password, cb)` and `cancel_join()` in
`examples/bar/network`: the key management from the access point's flags, the password checked before the call (its minimum
and 64 characters), a connection that stays only once it connected, a cancel or a failure that undoes it, and the state 30 of an
older connection that does not end the join. The network page: a click on a new open network joins it at once, a secured one
opens its password line (a secret field, Connect, Cancel); a wrong password opens it again, empty, with the text below; an enterprise
or WEP network says why. The password is one state of `control.kl`, emptied at every end. Golden cases: `run/bar_network_join`,
`run/bar_network_join_refused`, `inspect/bar_network_join` (its `fake.log` shows the arguments of the call, password included,
since the fake log is test data: ADR 0119 limits), and `test/bar_network` (14 rules). Not in it: nm-applet and other agents,
enterprise and WEP networks, hidden networks.

Done: #304 (branch `m15-304`): the sample bar has Bluetooth. The package `examples/bar/bluetooth` follows BlueZ on the system bus
(`GetManagedObjects` and the two signals; nothing is read without it): the adapter's switch, the known devices with their battery,
connect, disconnect and remove, and a search of ours that ends by Stop, by 30 s, by the panel or by the adapter. The Bluetooth tile
and page are in `control.kl`. Golden cases: `run/bar_bluetooth_values`, `_actions`, `_absent`, `inspect/bar_bluetooth` (the page,
the Remove question, the search with its StopDiscovery, Escape, a device that goes while busy, BlueZ that ends), and `test/bar_bluetooth`
(5 rules). The guide is `docs/guides/bluetooth.md`. What the example had to work around, in the example only: the battery is read
only while BlueZ has its interface (BlueZ removes it with the connection, and a source would keep the last value); `state` is a keyword
of the language (a parameter is named otherwise); an assignment is not an arm of a `match`; a search is not kept running (it disturbs
Bluetooth audio). Not in it: pairing (#305), a second adapter.

Done: #305 (branch `m15-305`): the sample bar pairs a new Bluetooth device. A click on a found device pairs it; the package
`examples/bar/bluetooth` serves the agent `/org/kachel/bluetooth/agent` on the system bus while the Bluetooth page is shown on an
open panel (one watch in `main.kl`, so every way out ends it) and registers it with BlueZ (`DisplayYesNo`; no default agent). It
accepts only the request for the device that the user clicked; a confirmation shows the six-digit code with Confirm and Refuse,
a passkey or PIN is shown to type, and a PIN or passkey request is refused. `found()` stays listed after the search, until the
agent closes. The guide is `docs/guides/bluetooth.md` ("Pairing"). Golden cases: `inspect/bar_bluetooth_pair` (the question and
Return, Confirm, a Tablet refused, a passkey with Cancel, the device's cancel, Escape twice, the panel closed during a question,
a request while the panel is closed), `run/bar_bluetooth_pairing` with the fake answers of the agent, and `test/bar_bluetooth`.
Changed: opening the page now registers the agent; `inspect/bar_bluetooth` keeps its expectations (its fake has no AgentManager1,
so the registration is refused and nothing it checks changes). What the example had to work around, in the example only: a
property read once in an event handler is still empty, so the name of a pairing is read while it is shown (`pairing()`); the
registration waits until BlueZ is on the bus (`bluez_up`, and a second register when it comes back); a fake `wait` moves the
fake clock past the early events of a case, so such a case starts with `clock.advance`. Not in it: a code typed on this machine,
a second adapter.
Found along the way and fixed: a state that could hold a function but held none (`Option[fn()]` that is `None`) made every reload of
a default shell compile before it started, and was lost on the interpreter; the value decides now, not the type (ADR 0110,
"Reloads (#282)", point 2, amended). The limit of the bench test of the sample bar rose from 4000 to 6500 ms (debug build): the bar grew,
and beside the other tests it took up to 4.7 s.

Done: #307 (branch `m15-307`): `kachel lock` locks the session with a built-in lock screen, and only a password that PAM grants opens
it. The session is locked before the program is read (22 to 160 ms in the nested niri), a monitor added while locked is covered, a
killed lock leaves the session locked and a new one takes over, and logind's `LockedHint` follows. The package is `kachel/lock`;
E0518 to E0520 and W0029 are new. The tests that really lock are in `crates/kachel-lock-test` (never packaged, a known password), only
on a nested niri and a headless sway; the golden cases are `run/lock*` and `inspect/lock*`. ADR 0117 "Built (#307)", guide
`docs/guides/lock.md`. Open for the user: the unlock with the real password on the laptop (#314). 
Done: #308 (branch `m15-308`): `kachel lock DIR` shows a Kachel program as the lock screen, with everything a shell has but popups, panels
and windows. `lock.linger(time)` keeps the screen for a leaving motion after a granted check (at most 1 s), keys typed before the first
frame reach the field, and a program with errors shows the fallback. ADR 0117 "Built (#308)", guide `docs/guides/lock.md` with a whole
program; golden `inspect/lock_program` and `run/lock_*`.

Done: #309 (branch `m15-309`): a lock program that fails gives way to the built-in lock screen, and the session is never open in between.
A panic, a program without a screen and Ctrl+Alt+Escape switch in place; a crash or a program that hangs or shows nothing for 5 s
gets a new process from a small parent process. W0030 names the reason on stderr. ADR 0117 "Built (#309)", guide `docs/guides/lock.md`
("When the program fails"); golden `inspect/lock_rescue_*`, `inspect/lock_leaving_panic`, `run/lock_rescue_*`.

Done: #310 (branch `m15-310`): the bar has its own lock screen (`examples/bar/lock`: its wallpaper and theme, clock, date, password card)
and locks by the button "Lock" of the control center, `kachel call session lock` and `loginctl lock-session`. `lock.start(program)` is
new in `kachel/lock`: niri starts the lock, so it outlives the shell. ADR 0117 "Built (#310)", guide `docs/guides/lock.md` ("Locking
from a shell"); golden `inspect/bar_lock`, `inspect/bar_session`, `inspect/lock_start`, and a nested niri test that kills the bar while
locked. Done: #311, `kachel/idle` with the source `longer_than(time)`, `--fake idle=FILE` and W0031; a
reload keeps the watches (guide `idle`).
Done: #312 (branch `m15-312`): the sample bar locks, switches the screens off and suspends after times without input, on battery and on
mains, all off until the user turns them on in the settings window. "Keep awake" pauses them (tile of the control center, cup in the
bar, `kachel call session keep_awake`). `niri.power_off_monitors()` is new. ADR 0118 "Built (#312)", guide `docs/guides/idle.md`;
golden `inspect/bar_idle`.
Done: #313 (branch `m15-313`): the sample bar locks the session before a suspend, also for the closed lid, when "Lock on suspend" is on in
the settings (off by default). It holds a delay of logind and releases it when the session is locked; a lock that was too slow is told
after waking. ADR 0118 "Built (#313)", guide `docs/guides/lock.md` ("Before a suspend"); golden `inspect/bar_sleep`, three tests on a private
bus in `tests/dbus.rs`.
Built: #314 (branch `m15-314`), the end of M15. Review findings fixed: a change to compiled code was refused for some closures (W0025, ADR
0110 "Amended in #314"); a password check that hangs ends after 60 s (ADR 0117); the lock before a suspend also starts when logind refuses
the delay (golden `inspect/bar_sleep_refused`); a Wi-Fi key of 64 characters must be hexadecimal. A run frees what the checker found after
its first frame: the bar at rest needs 15 MB less than at the end of M14 (goal: at most 5 MB more). Start and reload grew with the bar
(795 ms and 257 ms on the loaded server; the runtime alone is as fast as M14): ADR 0110 "Measured in #314". New guide
`docs/guides/widgets.md` (a foreign widget as a package). The user went through the list on the laptop and accepted M15.
Found there and fixed (branch `m15-unlock-red`): the screen flashed red on each unlock. A lock surface is now drawn on opaque black (ADR 0117,
"A lock screen is on opaque black"). Next: the user merges the pull request of M15 to `main`.

## M16 to M18 planned
Settled with the user in a grilling session (2026-12-31); ADR 0121 to 0123, SPEC 10.15 and 13. Spec issues: M16 #316 (tickets #317 to #333), M17
#334, M18 #335. Both specs were reviewed with the user later (M17 on 2027-01-01, M18 on 2027-01-02).
- **M16 "System services":** network, Bluetooth and power are built in with all their system settings; cards and profiles in `kachel/audio`.
- **M17 "System capabilities":** `kachel/system`, `kachel/nightlight`, `kachel/polkit`, `kachel/settings`, `std/http`, DDC/CI, time and language.
- **M18 "Validation shell":** `prompt/`, written from the documentation alone. Scope and look:
  - Bar (one per monitor, top or bottom, may hide, modules chosen and ordered in the settings), dock (off by default), launcher (programs, windows,
    calculator, emoji, commands, files), control center, one searchable window for the settings of the shell and the system.
  - Notifications with rules per program, media, tray, OSD (also Caps Lock and layout), clipboard with pinned entries, calendar, weather (Open-Meteo, a
    place typed by hand), wallpaper with transitions, monitors, desktop widgets, audio visualizer, system monitor with processes, overview of the
    workspaces, screenshots, lock screen, idle, session menu, polkit dialog.
  - Everything works by mouse and by keyboard (arrows or `hjkl`, `/`, `?`, Escape); each panel shows its keys in a status line.
  - Themes are terminal palettes of 16 colors, or come from the wallpaper; light and dark, also by the time of day. The shell writes a color file of
    its own for foot, kitty, ghostty and alacritty and for niri's borders. Look settings: panels attached or floating, corners, density,
    transparency, glow, CRT, amount of motion, font; 3 to 4 presets.
  - Not in it: greeter, plugins, other compositors, side bars, screen time, calendar accounts, image editor, Tailscale.
- The user has for the acceptance of M16: Bluetooth headphones, a Bluetooth keyboard, a battery without a charge limit, a WireGuard VPN. The rest is marked in the guides as not checked on real hardware.
- The three drafts of the look (`lazy`, `glow`, `soft`) are in `drafts/look/` (#357), with film strips, one start command each (`README.md`) and
  11 findings (`FINDINGS.md`). The bar's line and the frame are one contour on one surface: whole in all 336 grabs on a nested niri, at scale 1 and 1.25;
  on two surfaces it tears. Not checked: a real display, and the cost on the laptop while a panel moves.

## M16 in progress
Integration branch `m16-system-services`, one ticket after another.
- Done: #317 (branch `m16-317`): `kachel/power` is built in and sets the pattern of a service (ADR 0121): `start`, `available`, values without side effects,
  actions with one answer, `Problem` with a `Kind`, and `dbus.failure`, which sorts the errors. `examples/bar/power` is gone: the battery warnings are the
  package `warnings` of the bar, logging out is in `session`. The control center has "Hibernate" where logind allows it. ADR 0121 "Built (#317)", guide
  `docs/guides/power.md`; golden `run/power`, `run/power_none`, `inspect/bar_control_hibernate`.
- Done: #318 (branch `m16-318`): all batteries with health, cycles and power, the batteries of mouse, keyboard and headset, the charge limit, the reason of a limited
  profile, the holds and the programs that keep the machine awake, on the power page of the control center. Fixed on the way: after a hot reload `power.start` did nothing
  (now a rule for every service, ADR 0121 "Built (#318)"). Golden `run/power`, `inspect/bar_power`; `a_reload_keeps_the_power_package_working` in `hot_reload.rs`.
- Done: #319 (branch `m16-319`): a program takes logind's block on the lid and the power key (`kachel/power`: `take`, `give_back`, `taken`, `take_problem`, `lid_closed`);
  the block is a wish that outlives logind, and `start` forgets the old run's (ADR 0121 "Built (#319)"). The bar's settings "Closing the lid" and "Power key" (`system`,
  `nothing`, `lock`, `suspend`) and `kachel call power key`; a closing acts once while the block is held. The guide `docs/guides/power.md` has the lines for niri. Golden `run/power_switches*`, `inspect/bar_power_switches*`; dbus tests
  `a_take_holds_the_lid_block_under_logind_name_and_a_give_back_closes_it`, `a_block_ends_when_the_process_is_killed`, `a_reload_takes_the_block_anew_and_the_old_one_is_closed`.
- Done: #320 (branch `m16-320`): `kachel/bluetooth` is built in (ADR 0121, "Built (#320)"): every adapter with its devices, actions on a device or an adapter,
  search per adapter, pairing with a code (`pairing`, `pair`, `confirm`, `refuse`; 30 s for an answer), the kind `Canceled` for a refused pairing, and a reload that ends
  the old searches and pairing in BlueZ. The sample bar uses it, lists two adapters on its Bluetooth page, and its package `examples/bar/bluetooth` is gone. The guide
  is `docs/guides/bluetooth.md`. Golden `run/bluetooth_*` (fakes, both backends), `inspect/bar_bluetooth*`, `inspect/bar_bluetooth_adapters`, `test/bar_theme`;
  `crates/kachel-cli/tests/bluetooth.rs` on a private bus, with `a_reload_*`. Not checked on real hardware: two adapters, a real pairing and a real search.
- Done: #321 (branch `m16-321`): `kachel/bluetooth` has the visibility (`set_visible` with `Hidden`, `Always`, `For`), the names (`set_name`, `rename`), trust and block
  (`set_trusted`, `set_blocked`), the device `kind`, `address`, `trusted`, `blocked`, `signal` (RSSI while a search sees it), and the adapter `visible` (ADR 0121 "Built (#321)").
  The bar's Bluetooth page has a visibility button per chosen adapter, a detail part per device (one at a time, closed when it goes), the signal of a found device. The guide is
  `docs/guides/bluetooth.md`. Golden `inspect/bar_bluetooth_settings` (fakes, a device that goes and comes back), `run/bluetooth_settings`; `crates/kachel-cli/tests/bluetooth.rs`
  for the bus (a rename and a block that BlueZ signals, a refused timeout, an adapter that goes between the two calls). Not checked on real hardware: a visible adapter as other
  devices see it, a block of a connected device, and a pairing that another device starts.
- Done: #322 (branch `m16-322`): `kachel/bluetooth` types the code of a device that asks for a PIN or a passkey (`enter`, `Question`), and takes a pairing that
  another device starts while the program allows it (`allow_pairing`, `pairing_allowed`; off at the start). The sample bar allows it while its Bluetooth page is open and
  the chosen adapter is visible; the question is at the top of the page (ADR 0121 "Built (#322)"). The guide is `docs/guides/bluetooth.md`. Golden
  `inspect/bar_bluetooth_outside` and `inspect/bar_bluetooth_typed` (fakes), `run/bluetooth_pairing` (a PIN), `crates/kachel-cli/tests/bluetooth.rs` on a private bus
  (typing, outside answers, the ends of a pairing from outside, reloads). Not checked on real hardware: a pairing that a real device starts, and a PIN of a real device.
- Done: #323 (branch `m16-323`): `kachel/network` is built in (ADR 0121, "Built (#323)"): every wired and Wi-Fi adapter with its status, the networks of each
  Wi-Fi adapter, joins, connects and disconnects on the chosen adapter (`_on` forms), `issue()` with its adapter, the details of a connected adapter (address,
  gateway, DNS, speed, signal, band, hardware). The sample bar uses the package; with two or more adapters the page lists them, and the details are a row at its
  end. The guide is `docs/guides/network.md`. Golden `inspect/bar_network_adapters` (fake NetworkManager with four adapters), `run/network_values`, and the
  package tests. `inspect/bar_network_cable` (one cable, no Wi-Fi: its details are there).
  The old package `examples/bar/network/` and `test/bar_network` are deleted; its run cases are `run/network_calls`, `_failures`, `_join`,
  `_join_refused`, `_link`, `_list` and `_stop`. Not checked on real hardware.
- Done: #324 (branch `m16-324`): `kachel/network` is NetworkManager's secret agent (ADR 0122, "Built (#324)"): `on_question` registers `kachel.network`;
  a question has its fields, subject, message and `again`; `answer` hands the values over with `Save` or `AskEachTime`, `refuse` ends it; several wait in
  order; a reload, `stop_questions` and 115 s end the open one; a choice is an `Update` after the activation. The sample bar's control
  center shows the question on its network page. The guide has "Questions for a password" in `docs/guides/network.md`. Golden `run/network_questions*`,
  `inspect/bar_network_question` (fake NetworkManager with two questions, a panel closed by a click); `crates/kachel-cli/tests/network_agent.rs` on a private bus.
  Not checked on real hardware: a real NetworkManager's questions, and the secret in the real store.
- Done: #330 (branch `m16-330`): `kachel/audio` has the cards with their profiles (`cards`, `card_of`, `set_profile`), the ports of a device (`ports`,
  `set_port`), the balance (`balance`, `set_balance`) and the device of a stream (`stream_device`, `follows_default`, `set_stream_device`); the
  volume is that of the loudest channel. The private PipeWire tests run a test card (`crates/kachel-ir/tests/test_card.c`). The sample bar shows the ports,
  the profiles, the balance and the cards that are off. Guide `docs/guides/audio.md`; goldens `inspect/audio_cards` and `inspect/bar_sound_cards`
  (ADR 0113, "Built (#330)"). Not checked on real hardware: a headset's codec change, a balance on a real surround device.
- Done: #325: `kachel/network` reads a saved connection as a `Profile` (addresses, gateway, DNS, search,
  routes, the flags, the MTU), checks it (`check_profile`) and writes it back as a whole (`save_profile`), keeping every setting and key it does not know
  (ADR 0121 "Built (#325)", proposed). The sample bar's details show a DNS line with "Only these" and Save. The guide is `docs/guides/network.md`,
  "Addresses, DNS and routes". Golden `run/network_profile`, `run/network_profile_refused`, `inspect/bar_network_dns`; `crates/kachel-cli/tests/network.rs`,
  `network_agent.rs` (two reloads during and after a save). Not checked on real hardware: a real NetworkManager's answer to `Update`.
  The change is not applied to a running connection: that is #326.
- Done: #331 (branch `m16-331`): flight mode is program code of the sample bar (`examples/bar/flight/flight.kl`): Wi-Fi and the Bluetooth adapters go off and
  come back on leaving, also after a restart (`kachel-bar/flight.json`). With a keyboard, a mouse or a tablet connected, a switch-off asks first, on the flight tile,
  the Bluetooth tile and its page (`bluetooth-off-question`). ADR 0121 "Built (#331)"; the guides `docs/guides/network.md` ("Flight mode") and
  `docs/guides/bluetooth.md` ("Before Bluetooth goes off"). Golden `inspect/bar_flight`, `inspect/bar_flight_remembered`, `test/bar_theme` (the package tests).
  Not checked on real hardware: a keyboard that a real switch-off drops.
- Done: #326 (branch `m16-326`): `kachel/network` tries a change of an active connection (`try_profile`): it is applied and goes back after 15 s
  unless `keep_trial` keeps it, `take_back` undoes it now; `trial()` counts down, `trial_problem()` keeps a failed way back. With NetworkManager's checkpoint
  (permission `checkpoint-rollback` = `yes`) the change goes back even when the shell ends; without it the old settings are written back
  (ADR 0122 "Built (#326)"; the permission facts are there). The sample bar has "Apply" in the DNS line and the strip "Keep these settings? Back in N s"
  above the network page's questions. The guide has "Trials: a change that goes back". Golden `run/network_trial`, `run/network_trial_auth` (both fakes; the
  call order was checked in the fake's log by hand), `inspect/bar_network_trial`.
  Not checked on real hardware: a checkpoint of a real NetworkManager, and the polkit rule of NixOS.
  Review fixes (second commit): reload and recovery rules, countdown from the checkpoint, rollback result checked, late answers guarded by the trial's token,
  the bar's strip and the DNS line after a trial. Tests added: the fake trial tests in `network.rs` (call order, refusals, a failed way back) and
  `network_agent.rs` (reload with and without a checkpoint, a shell killed during a trial).
- Done: #328 (branch `m16-328`): `kachel/network` has a hotspot (ADR 0121, "Built (#328)", proposed): `hotspot_ability` (`Able`, `EndsWifi`, `Unable` with a
  reason), `hotspot_bands`, `hotspot`, `open_hotspot` (a saved hotspot is updated, the password is not stored), `close_hotspot`; `hotspot.kl` is the file, and
  `network.kl` does the rest (a saved access point is no known network, a hotspot is no link). The sample bar has the "Hotspot" row at the end of the Wi-Fi page.
  The guide is `docs/guides/network.md` ("Hotspot"). Golden `run/network_hotspot` (fake NetworkManager), `inspect/bar_hotspot`; `crates/kachel-cli/tests/network_hotspot.rs`
  (the fake's log: the close during an unanswered `Update`, the close and the reload of a starting hotspot, the second adapter, the password in bytes, the uuid,
  the `Update` arguments, the secret, the permission `no`, the known network). Review fixes (third commit): a close deactivates only our connection, no
  `Device.Disconnect` (autoconnect), ours by uuid, a second adapter refused, the password counted in bytes. Not covered: the bar's password placeholder (the
  inspector does not show it). Not checked on real hardware.
- Done: #327 (branch `m16-327`): `kachel/network` joins a hidden network (`join_hidden`, with the security the user chose) and an enterprise network with an
  802.1X login (`join_enterprise`, PEAP, TTLS or TLS, `login_problems`, `login_warnings`), in `network/enterprise.kl` (ADR 0121, "Built (#327)", proposed). The sample
  bar has the login line of an enterprise network and the row "Hidden network". The guide `docs/guides/network.md` has "Hidden networks" and "Enterprise networks".
  Golden `run/network_enterprise`, `run/network_hidden`, `inspect/bar_network_enterprise`; `crates/kachel-cli/tests/network.rs` checks the arguments of each login and
  the agent's refusal. Not checked on real hardware: a real 802.1X server and a hidden network of a real adapter.
- Done: #333 (branch `m16-333`): `kachel/network` has the other settings of a connection: `autoconnect`, `priority`, `metered`, the hardware address, the proxy
  and the name are in `Profile` and written back with the rest (`profile.kl`); `connections()`, `copy_connection`, `remove_connection`, `add_cable`, `add_cable_on`,
  `connect_with` and `set_password` are in `settings.kl` (ADR 0121 "Built (#333)", proposed). The sample bar's details have "Connect automatically" and "Metered".
  The guide is `docs/guides/network.md` ("Other settings of a connection"). Golden `run/network_settings`, `inspect/bar_network_settings`; the package tests of
  `address.kl`, `profile.kl`, `settings.kl`. Not checked on real hardware: a copy's connection with a real secret agent.
- Done: #332 (branch `m16-332`): the whole milestone was reviewed in four parts (network, secrets and VPN, Bluetooth and power, sound and flight mode), by reading
  and by runs on fakes on both backends. Fixed: `import_wireguard` splits `DNS` and `Address` at white space too; two peers with one public key, an empty DNS
  server and an empty search domain are faults; a PIN is at most 16 bytes; a save keeps NetworkManager's own guess of `metered`; `kachel doc` prints a
  declaration of several lines whole. Four tests hold a WireGuard add and save, a hidden and an enterprise join open and show that the inspector and the output
  hold no secret (`network_agent.rs`). Measured against M15 in ADR 0110, "Measured in #332": the first frame of the sample bar under niri 325 to 535 ms, a reload
  116 to 176 ms, memory at rest 194 to 236 MB; the way to get it back is #337 (built-in packages are analysed again at every start).
  A fresh agent built a network, Bluetooth and power panel from `kachel doc` alone; what it misread is fixed in the guides ("A fake to start from", the fake file in `dbus.md`).
- M16 is done: the user went through the list on the laptop on 2027-01-01 (Bluetooth headphones and keyboard, battery, WireGuard, the undo after 15 s) and accepted it. Merged into `main`.
- M17 (#334) is specified: settled with the user in a grilling session (2027-01-01), ADR 0124, ADR 0125 and the amendments in ADR 0025, 0113, 0114 and 0121.
- The tickets of M17 are #337 (M17-01) and #338 to #356 (M17-02 to M17-20), sub-issues of #334 with native "blocked by" dependencies.
- The tickets of M17:
  - #340 is done (branch `m17-340`, ADR 0121 "Built (#340)" and ADR 0089 "Amended for M17", proposed): `kachel/settings` reads, checks, follows and writes a program's settings file (`Plan`, `start`, `current`, `change`, `broken`, `write_problem`, `on_broken`, `replace_broken`); a broken file keeps the last good values and is told once; unknown fields survive a write; the natives `merge_raw` and `write_raw` are pure text (`kachel-rt/src/natives/settings.rs`). Guide `docs/guides/settings.md` (rewritten for the package, no bar); goldens `inspect/settings`, `inspect/settings_missing`, `inspect/settings_broken` on both backends; hot reload `a_settings_file_is_followed_across_a_reload`. Not checked on real hardware: an editor that renames the file, a NixOS home.
  - #341 is done (branch `m17-341`, ADR 0121 "Built (#341)", proposed): the sample bar keeps its settings with `kachel/settings`: the bar's
    code for reading, checking, watching and writing is gone; `Settings` is one flat record with the names of the file, `check` gives the
    messages of #306, and `in_use` is the one source of the values. A field the bar does not know stays in place; a new field comes last, so
    written files can list their fields in another order. `null` in a file is a mistake now (as in #340), the bar does not work around it.
    Fixed on the way: `inspect/settings_missing` had no `disk` directory (git does not keep an empty one).
  - #342 is done (branch `m17-342`, ADR 0125 "Built (#342)"): `std/http` with `get` over `https`, the worker pool, the owners of requests, the fake `--fake http=FILE` (answers in turn), the inspector `http.requests`, the guide `docs/guides/http.md` with the weather program, and the sample bar's weather under the calendar (`examples/bar/weather.kl`, setting `weather` in the file).
  - #343 is done (branch `m17-343`, ADR 0125 "Built (#343)", proposed): `std/http` sends `POST`, `PUT`, `PATCH` and `DELETE` with a text or JSON body (`send`, `Method`, `Body`); `http` reaches this machine and the home network only (`kachel_http::home_network`, the name resolved per hop and kept to the home addresses, the connection made to those); only a `GET` follows redirects, and nothing is repeated. The guide `docs/guides/http.md` has "A device at home" (Home Assistant's light, the token from a file); the sample bar has the lamp tile in the control center (`examples/bar/lamp.kl`, setting `lamp` in the file). Goldens `run/http_send`, `inspect/http_home`, `inspect/bar_lamp`, `inspect/bar_lamp_off`. Not checked on real hardware: a real Home Assistant, a real Shelly plug.
  - #348 is done (branch `m17-348`, ADR 0121 "Built (#348)" and ADR 0025 "Built (#348)", proposed): `kachel/nightlight` follows the sun at a place (`follow(Place(lat, lon), day, night, over)`, NOAA's formula, checked against the US Naval Observatory's table) or fixed times (`Times`). A user's `set` holds until the next change. The clock checks once a minute (no clock-set source in the runtime: one wake-up a minute at rest). The fake clock has `events` (jumps and zone changes). Guide `docs/guides/nightlight.md`; golden `inspect/nightlight_follow` on both backends; `kachel call bar sun` in the sample bar. Not checked on real hardware: a real sleep, a real zone change, the sun on a real display.
  - #352 is done (branch `m17-352`, ADR 0121 "Built (#352)", proposed): `kachel/polkit` asks for the account when several may answer (`users`, `choose`), and its `step` is a hidden password, a shown code, or a wait with the helper's text (a fingerprint, no field); errors and notes of the helper are shown. Guide `docs/guides/polkit.md`; the stand-in tests `tests/polkit.rs` and golden `inspect/polkit` on both backends. Not checked on real hardware: a real fingerprint reader, the real helper.
  - #337 is done (branch `m17-337`, ADR 0110 "Measured in #337", proposed): a bigger standard library costs the start no time any more. The built-in packages are
    checked side by side, a run leaves out the texts of the queries and lowers only what it reaches, once, and equal types are one value. First frame of the
    sample bar 296 ms (end of M16 477, M15 284), reload 152 ms (270, 200), at rest 173 MB (204, 164). A new built-in package that the program does not import
    costs nothing.
  - #338 is done (branch `m17-338`): the clock follows the zone of the system (ADR 0025, "Built (#338)"): without `TZ` the zone of `/etc/localtime` is used, and a change of it reaches every shown time while the run goes on. `TZ` comes first; the guide `docs/guides/services.md` says how it is now.
  - #353 is done (branch `m17-353`): `kachel/region` reads and changes the time zone and the network time (systemd's `timedate1`), and reads the language and the formats (`locale1`); a zone that the NixOS configuration sets is `Fixed` without a call (ADR 0121, "Built (#353)"). The guide is `docs/guides/region.md`, the sample bar shows the zone in the clock's date tooltip. Not checked on real hardware: a real zone change, a real polkit question, a real NixOS refusal text.
  - #344 is done (branch `m17-344`, ADR 0121 "Built (#344)", proposed): `kachel/system` is built in: `cpu(every)` and `memory(every)` are sources, measured
    on a thread of their own only while a reader is there. The control panel shows "CPU … RAM …" beside the Sound heading. Guide `docs/guides/system.md`;
    golden `inspect/system` on both backends. Measured: 50 ms of CPU in 30 s with a reader at one second, none without one.
  - #345 is done (branch `m17-345`, ADR 0121 "Built (#345)", proposed): `kachel/system` adds `graphics`, `temperatures`, `fans`, `traffic` and `disks`, each a source
    measured only while it is read (the disks on a thread of their own, with a one-second limit per reading). The control panel shows "GPU … disk …" beside the load. Guide `docs/guides/system.md`;
    golden `inspect/system` (both backends) and the unit tests of `system::{graphics,sensors,traffic,disks}`.
  - #350 is done (branch `m17-350`, on `m17-349`): `kachel/brightness` lists the external monitors over DDC/CI as `ddc:CONNECTOR` (ADR 0114, "Built (#350)"):
    the protocol in `brightness/ddc.rs`, one worker per real monitor (a thread) and fake timers on the event loop in `brightness/monitors.rs`, writes joined to the
    latest value, `external()` with `Unknown`, `Ready`, `NoBus` and `NoAccess`, and the sample bar's control panel acts on the display of the focused output. Golden
    `inspect/brightness_external` (quick, slow and silent fake monitors, an unplug with an open set, both backends), `inspect/bar_control_external` (the panel's line on
    `ddc:DP-1`), `run/brightness_external_nobus`, `run/brightness_external_unknown`; the unit tests of `ddc.rs`, `monitors.rs` and `uevent.rs`. Not checked on real
    hardware: a DDC monitor, the rights of `/dev/i2c-*`, a slow real monitor. The guide is `docs/guides/brightness.md`, "External monitors".
  - #349 is done (branch `m17-349`): `kachel/brightness` gives the callback of `set` a `Problem` with a `Kind` (ADR 0121), and a display names its niri
    output in `output` (ADR 0114, amended for M17). The sample bar's control panel names the output in the brightness heading when there are two displays.
    ADR 0114 "Built (#349)", proposed. Golden `inspect/brightness` (kinds and outputs) and `inspect/bar_control` (the heading); `crates/kachel-cli/tests/brightness.rs`;
    the unit tests of `sysfs.rs`. Not checked on real hardware: the output of the user's panel and of the desktop's backlights. The guide is `docs/guides/brightness.md`.
  - #354 is done (branch `m17-354`, ADR 0121 "Built (#354)", proposed): `kachel/niri` lists the keyboard layouts and switches to one, followed by niri's
    events; `kachel/keyboard` reads Caps Lock (the kernel's LEDs, polled only while a program follows them, W0033); the sample bar's OSD shows a layout and
    Caps Lock. Golden `run/keyboard_layouts`, `run/keyboard_caps_lock`, `inspect/bar_keyboard`; the guide is `docs/guides/keyboard.md`, and the layouts are in
    the niri section of `docs/guides/services.md`. A first switch waits for niri's layouts (socket tests). The fake's action log of a switch is tested
    (`niri_fake.rs`). Cost of the Caps Lock polling: 1 clock tick (10 ms) in 30 s against 0 without, alone, release, nested niri (ADR 0121). Not checked on real hardware.
  - #347 is done (branch `m17-347`, ADR 0121 "Built (#347)", proposed): `kachel/nightlight` sets the colour temperature of the displays
    through `zwlr-gamma-control-unstable-v1`: `set(kelvin, over)` glides, `off()` gives the colours back at once, and `temperature()` and
    `problem()` (Missing, Taken) show the state. A monitor that is plugged in later gets it; a reload keeps it. Golden `inspect/nightlight`,
    `inspect/nightlight_no_fake`, `inspect/nightlight_reload`, `inspect/bar_nightlight` on both backends. Checked on nested niri (no manager: Missing)
    and sway (manager offered, the headless output refused it: Taken). Not checked on a real display: the colours, the glide, a reload on a real display.
    The guide is `docs/guides/nightlight.md`.
  - #351 is done (branch `m17-351`): `kachel/polkit` is built in (ADR 0121, "Built (#351)", proposed): the agent of polkit for the session, the question with
    its program and user, a live conversation with polkit's helper (the socket where it exists, else `polkit-agent-helper-1`), a wrong password that can be
    tried again, a cancel that reaches polkit, questions in order, `OtherAgent` without a push, and a hot reload or a lost polkit that end the questions. The
    sample bar has the dialog (`examples/bar/polkit.kl`). Guide `docs/guides/polkit.md`; golden `inspect/polkit`; `crates/kachel-cli/tests/polkit.rs`. Not
    checked on a real polkit or helper. Next: #352 (accounts and more steps).
  - #346 is done (branch `m17-346`, ADR 0121 "Built (#346)", proposed): `kachel/system` lists the processes (`processes(every)`, by number, with their share of the processor and their
    memory) and has the actions `stop` (SIGTERM) and `force` (SIGKILL) on a process, named by its number and start. `end` is a keyword, so the action is `stop`. Guide `docs/guides/system.md`;
    the demo `examples/bar/processes/processes.kl` (the five busiest, with stop and force) is the last part of the control center. Measured: 67 ms of CPU in
    30 s at one read per second (a debug test build, 50 processes).
  - #355 (branch `m17-355`): `kachel/audio` gives the spectrum of the default output, `spectrum(bands, rate)` (ADR 0113, "Built (#355): the spectrum"):
    measured only while a program reads it, and read by the sample bar's sound panel while it is open. Golden `inspect/audio_spectrum`; PipeWire tests
    in `crates/kachel-ir/tests/audio_pipewire.rs`. Measured cost about 0.8 % of one core with 24 bands at 30 a second (headless, one run, alone).
  - #339 is done (branch `m17-339`, ADR 0124 "Built (#339)", proposed): a function with `where serde a` decodes into `a`; the type comes from
    the call that knows it, through generic functions, across packages and for a function used as a value. E0323 stays for a variable that
    nothing fixes, and its text says what to do. The guide `docs/guides/services.md`, LANGUAGE.md and SPEC 8 say how it is now.
  - #356 (branches `m17-356`, `m17-356b`): the whole milestone was reviewed in three parts (language, network and secrets, hardware) and the findings are fixed.
    The three that touched secrets: a password with `/`, `?` or `#` in an address was shown (`kachel_http::shown`), the cover warning W0024 showed the
    whole address, and the sample bar's polkit dialog kept a typed password for the next question (test
    `a_text_typed_for_a_question_never_answers_the_next_one`, red before the fix). Also: a monitor that misses a read is read again after 2, 10 and 60 s
    (`inspect/brightness_retry`), a glide has at most one step per kelvin, a lost display connection is a problem of the night light and the next
    `set` starts it again, a refused spectrum stream is tried again with pauses, and a measuring thread that panics is started again (W0034).
    Not shown by a test: the lost display connection, the pauses of the spectrum, a thread that the system refuses.
    A fresh agent built a panel with load, night light, an administrator question and a settings file from `kachel doc` alone; the gaps it found are
    closed (`polkit.md` "Testing the dialog", a fake for `system.md`, the messages for an assignment in a `match` arm and a call at the top level).
    Each guide says what was not checked on real hardware. Measured in ADR 0110, "Measured in #356".
- M17 is done: the user accepted it on 2027-01-02. Which points of the list were tried on which machine is not recorded, so the guides keep
  their notes on what was not checked on real hardware. Merged into `main`.
- M18 (#335) was settled with the user in a grilling session (2027-01-02, ADR 0123 "Amended in the M18 session"): two stages, the drafts of the look as the
  first ticket, the agents kept from the sources by their work order. Tickets #357 to #398 (M18-01 to M18-42); stage 2 begins after
  #383, when the user has changed over. #357 is done.
  The look is chosen (#358): the draft `soft`, as it is (ADR 0123 "The look"); the mix `drafts/look/mix.kl` was seen and not taken.
  #359 built a narrow sandbox for the agents; the user found it not worth its effort, and it is removed again (ADR 0123, point 4 of the
  amendment). What stays is the template `docs/agents/prompt-work-order.md` and the form of a finding in `prompt/FINDINGS.md`.
  #360 is done: `prompt/` has the bar, the components and the gallery (`kachel run prompt/gallery`), its tests are `prompt/tests/run.sh`,
  and Kachel's suite checks and starts it (`*/prompt*` in the golden cases). Its 24 findings led to four fixed bugs: `x` and `y` of a placed
  child glide (#399), `kachel call` prints nothing for `Ok(())` (#400), W0011 names the real reason (#401), `query symbols` prints doc comments (#402).
  #373 is done: `prompt/osd/`, with the calls `volume up|down|mute` and `brightness up|down`. What the 150 ms poll of Caps Lock costs at rest
  (finding 53) is measured on the laptop in #383. Finding 30 led to two more fixed bugs: a panic in a running shell is printed as it happens (#403), and a
  binding behind an `if` or in a `for` does not fail its component when the guard turns false (#404).
  #361 is done: `prompt/panels/` has one click-through surface per monitor that draws the bar's line and the open panel as one shape, the table of the
  panels (`entries`; a new one is one file and one line) and the keys; `parts/` has `Floating` for launcher, dialogs and toasts. Calls: `panels toggle|close`.
  What that surface costs on the laptop is measured in #383.
  Six parts are done, each in its own folder of `prompt/`: the launcher (#366), the tray (#374), the media (#375), the clipboard (#376), the session menu and the
  lock screen (#378), and the administrator's questions (#380). They share one field, one shake and one button (`parts/`). Tested with fakes only; real icons,
  a real lock and suspend, and the real polkit agent are looked at in #383. Their findings led to four fixed bugs: function values in element calls
  (#405), computed font names (#406), a start without niri answered `Ok` (#407), a waiting question started a helper of its own (#408).
  W0002 is printed once per process, not once per test (#409).
  #362 is done: `prompt/settings/` is the settings window (`kachel call settings open look`, search, keys) and `prompt/look/` the look as values:
  the user's file, a defaults file below it (`kachel/settings.json`, `kachel/defaults.json` in the configuration directory), and four presets. The lock screen follows it.
  A page is one entry of the table in `settings/`. #363 is done: `prompt/themes/`, families with a light and a dark side, accents, and palettes
  written for other programs; niri's `include` line is tried on the real niri in #383. #377 is done: `prompt/wallpaper/`.
  #365 is done: window title, load and battery are bar modules, chosen and ordered in the settings; a hidden bar still keeps its 36 px free (finding 207,
  Kachel cannot stop reserving the height of a bar that is on).
  #367 is done: the launcher also calculates, finds emoji and files and runs commands. Emoji show as empty boxes (finding 210), a replaced `find` is not
  ended (finding 212); the speed with many files was measured on 50 000 fake paths only.
  #368 is done: `prompt/control/`, the control center. A night light set by another program does not show in its tile (finding 228).
  #372 is done: `prompt/notifications/` with toasts, history, do not disturb and rules. A second notification service that runs already is not reported
  (finding 243), and a toast has no time line (finding 233).
  #379 is done: idle times for battery and mains; that a brightness another program changed stays is unit-tested only.
  #381 is done: the flake has `homeManagerModules.default` (`programs.prompt`), and `prompt/` has its README and guide with pictures. The unit was only
  evaluated, not started; the guide has no pictures of clipboard, session menu, media, calendar, tray, polkit and OSD.
  #364 is done: glow, CRT, drawn-in frames and motion are settings, all off by default. The CRT look is on the frame and the stage's seam only; a covered
  surface cannot be told (finding 197). #414 (a time shader did not redraw in a panel) was found by it and is fixed.
  Kachel bugs found and fixed on the way: #410, #411, #412 (a live switch between two components panicked), #413 (the D-Bus warning once per process).
  What was checked only with fakes is looked at in #383. #369 is done: `prompt/network/`. The read-only reason of a connection the system manages and a wrong password are not tested (findings 271, 278),
  and the details cannot be copied by click (finding 270).
  #370 is done: `prompt/bluetooth/`. Pairing started from the page is not tested (finding 284), and the battery has no warning colour (finding 282).
  #371 is done: `prompt/sound/`, with one place for the volume.
  #382 is done: the review of stage 1 (ADR 0123, "Changed in the review of stage 1"): titles in the frame line, no line of keys, panels that merge with the
  edge of the screen, a settings row in the control center, and bugs in most parts. `prompt/measure.sh` measures CPU and memory in about a minute
  (`--session` for the running shell). Checked with fakes and software rendering only.
  #383: the user uses the shell every day since 2027-01-02. Their findings are #422 and #423 (calm settings with dropdowns), in work. The veil that
  dims a monitor without a backlight is black now. Measured on the desktop: 4.4 % CPU and 284 MiB at rest, 20.8 % CPU while a panel moves
  (memory: #424); the numbers of the laptop are open.
  #392 is done: `prompt/screenshot/`, tried on a nested niri. The selection of a region and the click that opens the picture are not tested there.
  #393 is done: `prompt/load/` with the graphs of a minute, temperatures, disks and the processes. Ending a process was tested with fakes only.
  #391 is done: `prompt/overview/`. Moving and closing windows was tested with a stand-in for `niri msg` only.
  #390 is done: `prompt/dock/`, looked at on a nested niri at every edge. It found #429: a panel with a negative `exclusive_zone` now ignores the
  zones of the others, headless too; the stage of the panels and the veil of the dim use it.
  #396 is done: transitions of the wallpaper, colours from the picture as a family of their own, and the mode by time of day.
  #423 is done: the pages for sound, network, Bluetooth and the bar are one line per thing, the rest opens on demand; `prompt/flight/` holds the
  flight mode. The user's settings findings of stage 1 are all worked in.
  #389 is done: `prompt/weather/` (Open-Meteo, off until a place is set) and `prompt/dates/`. Tested against a stand-in for the service only.
  #385 is done: `prompt/energy/` and the page "power". Charge limit, profiles, the lid and hibernation were tested with fakes only.
  #387 is done: `prompt/clock/`, `prompt/layout/` and the pages "time" and "language"; the system's answers were tested with fakes only.
  #397 is done: `prompt/programs/` writes the colours for terminals and GTK; loading them in a real terminal is for the acceptance.
  #384 is done: VPN, hotspot and the addresses of a connection in `prompt/network/`; an OpenVPN file and a real NetworkManager are for the acceptance.
  In work: #386, #394. Done of stage 2: #384, #385, #387, #388, #389, #390, #391, #392, #393, #395, #396, #397, #422, #423.
- Done: #329 (branch `m16-329`): WireGuard and OpenVPN (ADR 0121 "Built (#329)", ADR 0122 "Built (#329): the secrets of a save"). `kachel/network`
  reads a WireGuard file as NetworkManager does, adds, reads and saves WireGuard connections, and imports an OpenVPN file through the service
  `org.kachel.Nmcli` (nmcli, started only by a real, non-headless bus); the kinds `NoPlugin` and `NoProgram` are new. The sample bar has the row
  "Import a VPN" at the end of its network page. Golden `run/network_wireguard`, `run/network_openvpn`, `inspect/bar_vpn_import`, `test/bar_theme`;
  `crates/kachel-cli/tests/network_vpn.rs`; the package tests of the reader. Not checked on real hardware: a WireGuard tunnel, an OpenVPN
  connection with its plugin, and a VPN password question. The guide is `docs/guides/network.md`, "VPN".
