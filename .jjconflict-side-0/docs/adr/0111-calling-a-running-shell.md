# 0111: `kachel call`, functions of a running shell

Date: 2026-12-27 · Status: accepted (decided by the user in the M14 grilling session). The points under "Details" are proposed (decided by
Claude, for review).

## Context
A key in niri has to open the launcher. niri can only start a program. Today a shell would have to serve an object on D-Bus, and the key would
call `busctl`. DankMaterialShell and Noctalia have a call of their own for this (`dms ipc call launcher toggle`).

## Decision
1. **A program offers functions under a target and a name**, and `kachel call TARGET FUNCTION [ARGS]` runs one:
   `kachel call launcher toggle`, `kachel call audio volume +5`.
2. **Arguments are typed**, and a function may give back a value or an error. A wrong name or argument is a clear message and an exit code
   other than 0.
3. **`--list` shows** what a shell offers with its types, and `--json` gives all answers as JSON.
4. **With one running shell, that one answers.** With several, `kachel call` refuses and lists them; `--shell PATH` chooses. It never guesses.

## Details (proposed by Claude, for review)
- A program offers a function with `calls.offer("launcher", "toggle", toggle)` from the package `kachel/calls`. The compiler reads the types from the
  function.
- The way is the inspector's socket (ADR 0031) with the methods `call` and `call.list`, not a second one: its directory is closed to other users, it is open
  in every run of a shell, and a reload already carries its waiting requests to the new program.
- Argument types are `string`, `int`, `float` and `bool`, read from the type of the function. An argument with a sign, such as `-5`, is a value and not
  an option.
- A call whose caller has gone is not run, so a key pressed while the shell was busy does not act later.
- The functions belong to the generation: a reload replaces them, and a call that arrives during a reload waits for the new ones.
- A panic in a function is answered as an error, and the shell goes on. A function that takes longer than 5 s gives an error to the caller.
- Two functions of the same target and name are a panic at the second one.
- Headless runs answer too, so a golden case can call a function.
- `kachel call` starts without the renderer and the compiler, because a key waits for it. Its time is measured and recorded.

## Alternatives
- **D-Bus only:** exists, but the command in niri's configuration is long, and names, types and errors have to be served by hand.
- **The inspector (`state.set`):** a tool for looking inside; it would bind the user's keys to the names of internal state.

## Built (#283)
Part A (`calls.offer`, the inspector's `call` and `call.list`) and part B (`kachel call`, its tests, the guide `calls`, the
SPEC section 11.9) are built. The corrections of part A: a float text out of range (`1e999`) is refused as E0047 (it parsed
to infinity, which JSON cannot carry, and ended the shell); a float result that is not finite is `null` on the wire
(`json.encode` writes it so), and `kachel call` prints it as `null`; an adapter answer that is not JSON is an internal
error to the caller, not a panic of the shell (`tests/golden/inspect/calls`).

### Measured (release build, #283)
`kachel call bar noop` on a headless copy of `examples/bar` that offers one function (`.agent-notes/measured-283/measure.py`,
results in `.agent-notes/measured-283/results.txt`): 50 calls after 5 warm ones, the time from the start of the process to
its exit: median 6.5 ms, p95 9.8 ms, min 5.8 ms, max 14.9 ms; every call exited with 0. The binary links libxkbcommon, libgcc_s,
libm and libc (`ldd`); `LD_DEBUG=files` shows five objects initialised at the start. `call_command` reads the socket
directory and talks to the sockets, so it never reaches the renderer or the compiler (point 6 of the work order); the
measurement was taken on the release build before the guide and the goldens of this commit, which change no code path.

### Decided (proposed by Claude, for review)
- `kachel call --list` prints a function without parameters without parentheses (`launcher toggle`), as the example of this
  ADR; with parameters `NAME(PARAM: TYPE, ...)`, and `: RESULT` for everything but `()`.
- A `null` result prints nothing only when `call.list` names its result `()`; otherwise `null` is printed (a non-finite
  float). If the list does not answer in 500 ms, it is printed.
- `--shell PATH` matches a shell whose program is that path, or whose project is the directory (a file's project is its
  directory, as `kachel run` reads it). No match is E0011 with the running shells; two matches are E0012 naming `--pid`.
- The probes of `--shell` and of the E0012 listing wait 500 ms per shell; a shell that does not answer is listed by its pid.
- The answer of `call` waits 5 s; after that E0049 (`the function ... did not answer within 5 s: it may still be running`).
- Usage errors are exit code 2 with E0024, as the other commands.
- A caller that half-closes its writing side is gone (the request is not run); `kachel call` does not half-close.

### Demo
`examples/bar` offers `bar date`: it shows or hides the date on every bar, with a state of its own (`date_pinned`), so that a
click on a clock still opens the calendar on that bar only.

### A key of niri in the test
`tests/nested_niri.rs` binds Escape to `kachel call` and presses it twice. The key goes to sway, where niri is the focused window: a
virtual keyboard on niri itself passes its bindings by. Only Escape works, as niri reads the first key code of `wtype` with its own
keymap, and `wtype` needs a pause before and after the key.
