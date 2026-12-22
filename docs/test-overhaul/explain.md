# explain

| Old case | What it checked | New case | Covered by |
|---|---|---|---|
| e0001 | `kachel explain E0001` prints the file-not-found text: a path that does not exist, such as a misspelled name `empty.kel` or the wrong directory; the wrong and corrected commands are shown. |  |  |
| e0009 | `explain E0009` describes the fake time file error of `--fake time=FILE`: a wrong `start` such as "19.12.2026 12:34" is not RFC 3339; the corrected JSON adds a zone `Europe/Berlin`. |  |  |
| e0010 | `explain E0010` names `--fake SERVICE=FILE` with the built-in fakes `time` and `niri`; the wrong example uses `dbus`, which has no fake; the corrected form is `--fake time=clock.json`. |  |  |
| e0019 | `explain E0019` for an unknown or missing `--stage`: lists the stages clif, mono and low with their meaning; the wrong example `--stage=ast` is corrected to `--stage=clif`. |  |  |
| e0020 | `explain E0020` for `dump --function NAME` naming a function `main never reaches`: only compiled functions have CLIF; the wrong `helper` is corrected to `main`. |  |  |
| e0021 | `explain E0021` for `bench` on a directory without a program: the bench layout of subdirectories with a `pub fn main()` is explained; the wrong `bench empty` is corrected to `bench bench`. |  |  |
| e0029 | `explain E0029` on a frame the GPU cannot draw: three causes (a scale that rounds the surface to 0 pixels, a side above the GPU limit, a full glyph atlas), with two wrong and two corrected commands. |  |  |
| e0030 | `explain E0030` for a missing run-time library, `libwayland-client.so` or `libvulkan.so.1`, when run outside the devshell with no run path; the corrected forms are `nix develop -c cargo run` and `nix build .#kachel`. |  |  |
| e0316 | `explain E0316` for comparing functions with `==` or `<`: the operators that need comparable operands are listed; the wrong `inc == inc` is corrected to `inc(1) == inc(1)`. |  |  |
| e0317 | `explain E0317` for the ambiguous `None == None`: the payload of None has no type; the corrected program annotates `let none: Option[int] = None`. |  |  |
| e0320 | `explain E0320` for `for x in 3`: a for loop iterates arrays, ranges and maps, and a parameter of unknown type counts as an array; the corrected loop uses `range(0, 3)`. |  |  |
| e0321 | `explain E0321` for indexing an int, `n[0]`: only an array can be indexed and a map has no index syntax; the corrected program indexes the array `[5]`. |  |  |
| e0322 | `explain E0322` for `try` in a function returning int: try needs a function returning Option or Result; a test block or a top-level let is not a function; the corrected function returns Option. |  |  |
| e0323 | `explain E0323` for `json.decode(s)` with an unknown decode type: the type must be known at the call; the corrected program annotates `let r: Result[int, string]`. |  |  |
| e0324 | `explain E0324` for `let f = json.decode` used as a value: the name must stand in a call; the corrected program calls `json.decode("1")` with an annotation. |  |  |
| e0503 | `explain E0503` for index out of bounds: `xs[3]` on a 3-element array panics with exit 101; the corrected program checks `3 < len(xs)` first; std/array set, insert and remove panic too. |  |  |
| e0504 | `explain E0504` for a failed `assert(len(xs) == 3)`: the program stops with exit 101 and a stack trace that repeats the condition; the corrected assert checks length 2. |  |  |
| e0505 | `explain E0505` for `panic(msg)`: stops with exit 101 and the message; the wrong `pick` panics on a missing item, the corrected version returns Result. |  |  |
| e0506 | `explain E0506` for stack overflow at depth 20000: a recursion like `down` that never stops; the stack keeps 20 innermost frames plus main; the corrected program uses a while loop. |  |  |
| e0511 | `explain E0511` for `time.now(0ms)`: an interval of zero or less panics with exit 101; the corrected call uses `time.now(1s)`. |  |  |
| e0512 | `explain E0512` for `proc.lines` with an empty argv: the call panics with exit 101, while proc.run and proc.spawn return Err "proc: empty command"; the corrected argv is `["echo", "hi"]`. No exit file. |  |  |
| unknown | `explain E9999` with an unknown code: no stdout, stderr `error[E0024]: unknown code: E9999`, exit 1; the only explain case that fails. |  |  |
| w0004 | `explain W0004` for niri unreachable: `NIRI_SOCKET` names a socket no compositor listens on; text says retry after 1s, doubling up to 30s, and the run goes on with the exit code unchanged. |  |  |
| w0005 | `explain W0005` for a refused niri action: `niri.focus_workspace(99)` names a workspace niri does not have; the corrected id comes from niri.workspaces; actions are not retried. |  |  |
| w0006 | `explain W0006` for an event niri sends that the service does not use: a window it never saw; the wrong example has no code block and the corrected text says nothing needs doing. |  |  |
| w0010 | `explain W0010` for hot reload that cannot watch a directory: `chmod 000 src/old` makes a subdirectory unreadable; the corrected step makes it readable or moves it out of the project. |  |  |
