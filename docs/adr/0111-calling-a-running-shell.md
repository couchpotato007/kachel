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
- The way is a socket of the shell in the user's runtime directory, as the inspector's; other users cannot reach it.
- Argument types are `string`, `int`, `float` and `bool`, read from the type of the function. An argument with a sign, such as `-5`, is a value and not
  an option.
- The functions belong to the generation: a reload replaces them, and a call that arrives during a reload waits for the new ones.
- A panic in a function is answered as an error, and the shell goes on. A function that takes longer than 5 s gives an error to the caller.
- Two functions of the same target and name are a panic at the second one.
- Headless runs answer too, so a golden case can call a function.
- `kachel call` starts without the renderer and the compiler, because a key waits for it. Its time is measured and recorded.

## Alternatives
- **D-Bus only:** exists, but the command in niri's configuration is long, and names, types and errors have to be served by hand.
- **The inspector (`state.set`):** a tool for looking inside; it would bind the user's keys to the names of internal state.
