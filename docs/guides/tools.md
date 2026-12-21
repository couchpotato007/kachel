# Tools

The developer tools: `kachel render`, `kachel dump`, `kachel query`, `kachel bench` and hot reload.

## Rendering (`kachel render`)

`kachel render PATH --component NAME [--props JSON] --size WxH --out FILE.png [--scale N] [--background COLOR]` draws one
component of the root package to a PNG and writes the scene next to it as `FILE.json`. `--props` is JSON in the
std/json mapping; omitted props take their defaults.
Rendering uses wgpu (ADR 0037, ADR 0060). Headless it needs a Vulkan device: lavapipe through `VK_ICD_FILENAMES`, as the devshell sets it; without one the command stops with E0028; E0029 when the frame is too small or too large for the GPU.

## Hot reload

A shell reloads when its project changes (SPEC 10.6, ADR 0034). From its first surface on, `kachel run` watches the
`.kl` files and checks them again 100 ms after the last change.
- No errors: `main` runs again in a new generation; a bar on the same output and anchor is the same surface.
- A component keeps its `state` by value if its path (`Bar/Counter`, `[key]` for a `for` item), name and printed type
  are unchanged, and every enum the type reaches (its name, variants and payload types) matches; an enum that gains or
  renames a variant resets the states that hold it. Records, arrays, maps and regexes are kept; a state whose type
  reaches an element or a signal starts over. On the JIT a closure in state keeps running its old code until the state
  is replaced, even when its function was edited; on the interpreter (see Limits in docs/LANGUAGE.md) such a state starts over. Errors keep
  the running version and go to stderr.
- The JIT keeps its compiled code across reloads: a reload compiles only the functions whose keys are new or changed
  (`reload.status` `"compiled"`).
- The fake clock and the fake niri (`--fake`) go on across a reload: the virtual time and the scripted events continue.
- `kachel inspect ... reload.status` gives `{"generation", "pending", "ok", "diagnostics", "ms", "compiled"}`: `ms` is
  the time of the last reload (from the debounce to the start of the new `main`), `compiled` the instances it compiled
  on the JIT (`null` on the interpreter); both are `null` before the first reload. `--no-reload` turns the reload off.

## Inspecting code (`kachel dump`)

`kachel dump PATH --stage=mono|low|clif [--function NAME] [--json]` prints the program after one stage (ADR 0041, ADR 0054):
`mono` the instances of each function with their types, `low` the reference counting plan of each instance (`owned` or
`borrowed` parameters, `dup`, `move`, `borrow`, `drop`, `drop_reuse`, `reuse`, `tail call`), `clif` the Cranelift IR the JIT
makes of it. `--function NAME` shows one function. A construct the JIT refuses is E0017 at `low` and `clif`.

## Queries (`kachel query`)

`kachel query` answers questions about a project for agents (ADR 0010). The project is the `--root` directory (default:
the current one), analysed even with errors. Positions are `FILE:LINE:COL` (1-based, columns in Unicode scalars).
- `type-at FILE:LINE:COL`: the innermost expression or pattern there, with its type.
- `symbols PATH`: the top-level items, tests and intrinsics under PATH, or of a standard package (`symbols std/option`),
  with kind, visibility, type, span and the `---` doc comment.
- `defs FILE:LINE:COL`: the definition of the name at the position. A record field has no definition.
- `refs FILE:LINE:COL`: the symbol at the position and all its references, its definition included.

Errors: `E0003` (position outside the file), `E0004` (malformed position); a missing file is `E0001`, and a source file
that is not valid UTF-8 or cannot be read is `E0005`.

## Benchmarks (`kachel bench`)

`kachel bench [--json] [--runs n] [--compile-only] PATH` measures each benchmark program at PATH on the JIT (ADR 0056,
ADR 0059): a program, or a directory whose subdirectories each have a `main`. It reports the compile time and the min
and median of `--runs` runs (default 5). `--compile-only` times the compile alone, the way to time a program with a
shell. No program at PATH is `E0021`. The benchmarks are in `bench/`, each with a C reference `ref.c`.
