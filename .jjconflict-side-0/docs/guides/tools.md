# Tools

The developer tools: `kachel render`, `kachel dump`, `kachel query`, `kachel bench` and hot reload. `kachel call` runs a
function that a running shell offers, and `kachel inspect` (the guide `inspector`) talks to it: `kachel doc guide calls`.

## Rendering (`kachel render`)

`kachel render PATH --component NAME [--props JSON] --size WxH --out FILE.png [--scale N] [--background COLOR]` draws one
component of the root package to a PNG and writes the scene next to it as `FILE.json`. `--props` is JSON in the
std/json mapping; omitted props take their defaults.
Rendering uses wgpu (ADR 0037, ADR 0060). Headless it needs a Vulkan device: lavapipe through `VK_ICD_FILENAMES`, as the devshell sets it; without one the command stops with E0028; E0029 when the frame is too small or too large for the GPU.

## Pictures on the worker

A computed `Image` path is read on a worker thread (`styles.md` "Images"). A picture that cannot be shown prints
`warning[W0017]` on stderr, once per path and per change of its file; `kachel explain W0017` says what to do. The worker
thread never holds up the exit of the process. On a fake clock (`--fake time=FILE`) the frame waits for the reads of the
pictures before it is drawn, so a golden run is the same every time; a read held up by a FIFO that nothing writes holds
such a run too.

A picture file changes while the shell runs: a computed picture is read again, without a reload, and the old picture
stays until the new one is ready. A fixed picture's file is a reload, as a shader file is. The next generation shows the
pictures the last one had ready. `--no-reload` turns both off.

## Fonts

A `font` that no face of `fonts/` has is `warning[W0018]` at the literal, with the similar names; a computed one prints
W0018 on stderr once per name. A file in `fonts/` that is not a font is `warning[W0019]`, once, with its name and the reason.
`kachel explain W0018` and `kachel explain W0019` say what to do. A name that is a system font (`styles.md` "System
fonts") is found only on the machine that runs `check`: the same program on another machine may give W0018 for it. A
font file that changes is a reload when the program uses `font`, and `--no-reload` turns it off (`styles.md` "Fonts").

## Backends (`kachel run --backend`)

Without `--backend`, a shell starts on the interpreter, so its first frame does not wait for the compiler. Another thread
compiles the program, and the running shell changes to the compiled code between two handlers; no state is lost (ADR 0110). A
program without a surface runs on the JIT from the start. `--backend=interp` and `--backend=jit` keep one backend from the
first frame on: use them for measurements. A shell that cannot change stays on the interpreter and warns (W0011, W0025, E0026).

A reload of a default shell takes the same way: its new generation starts on the interpreter and changes to compiled code in
place. A reload that keeps a state with a closure goes on the JIT from the start, as the interpreter cannot take such a state over
(ADR 0110, "Reloads (#282)"). `--backend=jit` and `--backend=interp` reload as before.

`kachel inspect backend` shows which backend runs and how far the change is. `KACHEL_CHANGE_AT` holds the moment in a test:
`turn:N` changes at turn N of the event loop, `ask` when `kachel inspect backend change` asks, `never` not at all.

## Hot reload

A shell reloads when its project changes (SPEC 10.6, ADR 0034). From its first surface on, `kachel run` watches the
project and checks it again 100 ms after the last change. Which files count (ADR 0079, `kachel-ir` `watch.rs`):

- A `.kl` or `.wgsl` file that is written, made or removed: a reload, whether a program names the `.wgsl` file or not.
- A directory that is made or removed, or an overflow of the watch queue: a reload.
- A `.ttf` or `.otf` file directly in `fonts/`: a reload when the program uses `font`.
- The file of a fixed `Image` path: a reload.
- The file of a computed `Image` path that is written or moved in: read again, without a reload. Its removal is no read.
- Any other file (a `.txt`, a picture no program names, a font in a subfolder): nothing.

A faulty `.wgsl` file is a failed check like a faulty `.kl` file: its diagnostic (E0337, E0340) names the file, and the
running look stays (ADR 0079).
- No errors: `main` runs again in a new generation; a bar on the same output and anchor is the same surface.
- A component keeps its `state` by value if its path (`Bar/Counter`, `[key]` for a `for` item), name and printed type
  are unchanged, and every enum the type reaches (its name, variants and payload types) matches; an enum that gains or
  renames a variant resets the states that hold it. Records, arrays, maps and regexes are kept; a state whose type
  reaches an element or a signal starts over. On the JIT a closure in state keeps running its old code until the state
  is replaced, even when its function was edited; on the interpreter (see Limits in docs/LANGUAGE.md) such a state starts over. Errors keep
  the running version and go to stderr.
- Package state (ADR 0090) is kept by its package path (`theme`, `main` for the root package), its name and its
  type, by the same rules; a `derived` value is computed again from the kept state.
- The JIT keeps its compiled code across reloads: a reload compiles only the functions whose keys are new or changed.
  A default shell's reload compiles in the background after it starts on the interpreter, and `reload.status` `"compiled"`
  gives the count once that change is applied.
- The fake clock and the fake niri (`--fake`) go on across a reload: the virtual time and the scripted events continue.
- The fake files (`--fake fs=DIR`) go on across a reload too: a write before the reload is read after it.
- The connection to the D-Bus bus (`kachel/dbus`) goes on across a reload, and a call of the old program is never answered
  to the new one. A fake D-Bus (`--fake dbus=FILE`) goes on too, with its log; see `kachel doc guide dbus`. A run without a flag
  connects to the bus by itself; `--real dbus` gives the bus to a headless run, `render` and `test`.
- The pictures that are read or failed are kept across a reload; a picture being read is read again.
- `kachel inspect ... reload.status` gives `{"generation", "pending", "ok", "diagnostics", "ms", "compiled", "change"}`: `ms` is
  the time of the last reload, from the start of the reload to the first frame of the new program (`null` until then, and for a
  shell without a bar it ends at the start of `main`); `change` is the state of the change to compiled code, as `backend` gives it;
  `compiled` the instances the last compile made (`null` while a compile runs and before the first reload). `--no-reload` turns the
  reload off.

## The fake D-Bus: calls of other programs (`--fake dbus=FILE`)

The fake's events are listed in `kachel doc guide dbus` ("Fakes and the real bus"). A `"call"` event is another
program's call to the shell: `{"after_ms": N, "call": {"service", "path", "method", "interface", "args", "sender"}}`,
with `interface` and `args` optional and `sender` `:1.100`. The shell answers when it owns `service`, else with
`ServiceUnknown`. Its answers and its other log lines go to `--fake-log FILE`, one JSON line each: `DbusOwn` (`owned` or
`waiting`), `DbusServe`, `DbusReply` (the sender, path, interface, method, and `values` or `error`), `DbusEmit` and
`DbusRelease`. The guide "Serving" section has a run with its log.

## Inspecting code (`kachel dump`)

`kachel dump PATH --stage=mono|low|clif|wgsl [--function NAME] [--json]` prints the program after one stage (ADR 0041, ADR 0054):
`mono` the instances of each function with their types, `low` the reference counting plan of each instance (`owned` or
`borrowed` parameters, `dup`, `move`, `borrow`, `drop`, `drop_reuse`, `reuse`, `tail call`), `clif` the Cranelift IR the JIT
makes of it, and `wgsl` the WGSL of each Kachel shader function (ADR 0083). `--function NAME` shows one function. A construct
the JIT refuses is E0017 at `low` and `clif`; a construct the GPU subset refuses is E0346 at `wgsl`.

## Formatting (`kachel fmt`)

`kachel fmt [--check] [--json] PATH` formats a file, or every `.kl` file of a directory, in place (ADR 0088). It has no settings:
2 spaces of indentation, one space round operators, `{a = 1}` for a record and `Row { gap = 1px }` for an element, at most one blank
line, and one round every item of several lines. Your line breaks, strings and comments stay. It prints the files that it changed.
- `--check` changes nothing and prints the files that are not formatted. Exit codes: 0 all are formatted, 3 one is not, 1 an error.
- `--json` prints `{"files": [...], "files_checked": N, "diagnostics": [...]}`; `files` are the changed ones, or with `--check` the ones
  that are not formatted.
- A file with a syntax error is left as it is and its diagnostics are printed; the other files are formatted.

## Queries (`kachel query`)

`kachel query` answers questions about a project for agents (ADR 0010). The project is the `--root` directory (default:
the current one), analysed even with errors. Positions are `FILE:LINE:COL` (1-based, columns in Unicode scalars).
- `type-at FILE:LINE:COL`: the innermost expression or pattern there, with its type.
- `symbols PATH`: the top-level items, tests and intrinsics under PATH, or of a standard package (`symbols std/option`),
  with kind, visibility, type, span and the `---` doc comment.
- `defs FILE:LINE:COL`: the definition of the name at the position. A record field has no definition.
- `refs FILE:LINE:COL`: the symbol at the position and all its references, its definition included. It finds components
  and types too: a component's uses are the elements that name it, a type's are the annotations that name it. A prop of a
  component element counts as a use of the prop in the component's head.
- `complete FILE:LINE:COL`: the names that can stand at the position and start with the letters before it: local names (the
  nearest first), the items of the package, imported packages, built-in names and keywords; only types where a type stands.
  After `geo.` the public contents of the package, after an enum's name and a dot its variants, after a record its fields.
  Inside an element or a modifier block the props that it does not set yet come first, the required ones (`required`) before
  the others; where an enum is expected (`justify = `, an argument, `==`, an arm of a `match`) its variants come first. Each has
  `name`, `kind`, `signature` and `doc`. The file can be unfinished there and have errors elsewhere. Where a new name is written, and in
  a comment or a string, the answer is empty.
- `rename FILE:LINE:COL NAME`: the edits that rename the name at the position in the whole project, interpolations included.
  No file is changed: apply `edits` (`file`, `span`, `text`; the paths are relative to the root) from the last to the first. A
  shorthand keeps its meaning (`{text}` becomes `{text = label}`), a prop is renamed in the head, the component and all calls,
  and an import without an alias gets one. The project with the edits is checked before the answer. A refusal has exit code 1:
  `E0037` the project has errors, `E0038` the name has no single definition in the project (a record field, a name of a
  standard package or of the language), `E0039` the new name is not valid, `E0040` it clashes, `E0041` a name would mean
  something else. Comments and the names in other tools' files are not changed.

Errors: `E0003` (position outside the file), `E0004` (malformed position); a missing file is `E0001`, and a source file
that is not valid UTF-8 or cannot be read is `E0005`.

## Benchmarks (`kachel bench`)

`kachel bench [--json] [--runs n] [--compile-only] PATH` measures each benchmark program at PATH on the JIT (ADR 0056,
ADR 0059): a program, or a directory whose subdirectories each have a `main`. It reports the compile time and the min
and median of `--runs` runs (default 5). `--compile-only` (not together with `--runs`) times the compile alone, the way to time a program with a
shell. No program at PATH is `E0021`. The benchmarks are in `bench/`, each with a C reference `ref.c`.

## Frame times (`KACHEL_FRAME_LOG`, `scripts/panel-motion.sh`)

`KACHEL_FRAME_LOG=FILE kachel run ...` appends one JSON line per frame that draws a surface (#126), to FILE (created if
missing). The frame's `t` is the frame time in ms, `wall_us` and `cpu_us` cover the whole frame in microseconds (CPU time of
the thread, apart from the wait on the compositor), and `present_us` is the part of `cpu_us` that the presents took (#128).
`surfaces` lists the surfaces drawn in drawing order, each with its `layout` (`full` or `reused`, ADR 0064), whether it
was `presented` (#128: a surface whose draw list did not change is not presented, and a frame that only skips is still logged)
and its `nodes`: the number of nodes that the program changed, added or removed in the frame (0 for a frame that only moves).
A surface that did not change and does not move is not drawn and not listed:

```
{"t":1234,"wall_us":812.4,"cpu_us":640.1,"present_us":35.2,"surfaces":[{"name":"bar-DP-1","layout":"reused","presented":false,"nodes":0},{"name":"panel-1","layout":"full","presented":true,"nodes":3}]}

Each surface entry also has `"texture"`: how its panel was drawn as a texture (M7-05, ADR 0078). `none` means the frame
draws the panel as it always did (no motion, or a motion other than a slide of its `translate_x`, `translate_y` or
`opacity` at 0 or 1). `drawn` means the content of the panel was painted once into a layer (a new one, because the
content changed or the slide started), and `moved` means the same layer is moved by the frame: its content did not
change. Bars are always `none`. The first frame after a slide is `none`, and the GPU frees the layer then.
```

Without the variable nothing is timed. A file that cannot be written prints W0016 once and the run goes on without the log.
Every generation of a hot reload writes to the same file.

`scripts/panel-motion.sh KACHEL_BINARY [headless|wayland] [CYCLES] [-- RUN_ARGS...]` measures the calendar's slide: it runs
`examples/bar`, opens and closes the calendar CYCLES times (default 40) with the pointer on it, and reads the frame log.
`headless` (default) uses the fakes of `tests/golden/inspect/sample_bar` and a fake clock; `wayland` runs on the current
`$WAYLAND_DISPLAY` with a real clock and also reports the shell's CPU percent. RUN_ARGS go to `kachel run`. The output has one
line for the `slide` frames (those that present a panel) and one for `all` frames: count, median, p95 and max of `cpu_us` and
`wall_us`, and the panel layouts that were `full` and `reused`. The script needs only bash, awk and sed.

## Making a package from an interface (`kachel dbus`)

`kachel dbus FILE.xml` (or `--service NAME --path PATH`) makes the Kachel package of a D-Bus interface, to check in;
`--out FILE.kl` writes it. `kachel dbus --serve` (the same inputs) makes the serving side instead: `Handlers`,
`Properties`, `serve`, `set_NAME` and `emit_NAME`, in a file of its own. The packages and their names are in `kachel doc
guide dbus`.

## Command line: help, version, errors, completions

`kachel --help` lists the commands, and `kachel COMMAND --help` lists the arguments of one command with a description; both
exit with 0. `kachel --version` prints the version. A command line that clap refuses prints E0024, then clap's message, which
names the argument (a mistyped flag comes with a similar one, such as `'--json'`), and the usage, and exits with code 2.
`kachel explain E0024` tells the rest.

`kachel completions bash|zsh|fish` prints the completion script of a shell. Install it once per shell:

- bash: `kachel completions bash > ~/.local/share/bash-completion/completions/kachel`
- zsh: `kachel completions zsh > "${fpath[1]}/_kachel"`, into a directory of `fpath`; the shell then loads it with `compinit`
- fish: `kachel completions fish > ~/.config/fish/completions/kachel.fish`

## Language server (`kachel lsp`)

`kachel lsp` serves the Language Server Protocol on stdin and stdout (ADR 0086). It checks the project of the open file
with the unsaved texts of the open buffers, so the errors show while you type, in files that import the changed one too,
and a change on disk of a file that is not open is seen. A diagnostic's fixes are offered as quick fixes
(`textDocument/codeAction`). It also answers hover (the signature, the doc comment and the package of a name; a built-in
function or element has no doc text, only its signature), definition, references (`context.includeDeclaration` is honoured),
document symbols (hierarchical: the variants are children of their enum) and workspace symbols (letters in order, ignoring
case, over the projects; the standard packages are not listed).
A definition in a standard package (`std/...`, `kachel/...`) opens a real read-only file in the cache directory,
`$XDG_CACHE_HOME/kachel/std/...` (else `~/.cache`); see ADR 0086 "Built (#204)". A name Kachel implements itself (an intrinsic,
a built-in) has no source: the definition is null and the server says so. The project of a file is the root that the client names in `initializationOptions.roots`
(the longest one that contains it), else the nearest directory upwards with a `main.kl`, else the file on its own.
Positions are UTF-16, as LSP asks. It takes no arguments; `--stdio` is accepted and ignored. Exit code 0 after `shutdown`
and `exit`, else 1. The Neovim plugin starts it (`kachel doc guide editor`).

