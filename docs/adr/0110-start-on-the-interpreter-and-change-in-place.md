# 0110: A shell starts on the interpreter and changes to the JIT in place

Date: 2026-12-27 · Status: accepted (decided by the user in the M14 grilling session). The points under "Details" are proposed (decided by
Claude, for review). Amends ADR 0035 (point 1, "no mixed execution") and ADR 0059 (the default backend).

## Context
`kachel run` compiles the whole program before the first frame. Measured on the user's machine (i5-1135G7, Iris Xe, niri 26.04, 2026-12-27,
release build of ecdf6004, `examples/bar`, empty state, private bus, three runs each), time until the first frame is in the frame log:

| icon directories | interpreter | JIT |
|---|---|---|
| devshell, 44 data directories | 1.24 to 1.73 s | 2.80 to 2.90 s |
| the user's session, 11 | 0.48 to 0.52 s | 1.98 to 2.04 s |
| none (`KACHEL_ICON_DIRS` on an empty directory) | 0.30 to 0.35 s | 1.57 to 1.71 s |

So the JIT costs 1.3 to 1.6 s. The rest of the slow start is the icon lookup (ADR 0106, "Measured for M14"), not the GPU: the first frame with
the start of the GPU took about 0.18 s in the frame log. At rest the bar needs 117 MB on the interpreter and 99 MB on the JIT (one run each).

## Decision
1. **Without `--backend` a shell starts on the interpreter.** Another thread compiles the same program. `--backend=jit` and
   `--backend=interp` keep one backend from the first frame on.
2. **The change happens in place.** The runtime, the state, the surfaces, timers, subscriptions, bus names and open calls stay as they are;
   only the code behind the function values is replaced. `main` does not run again.
3. **It happens between two handlers.** The program thread runs no program code then, so no other quiet moment is needed.
4. **All or nothing.** When a function value cannot be matched to compiled code, the generation stays on the interpreter. State is
   never lost for it.
5. **A file saved during the compilation** drops its result. An old program never replaces a new one.
6. **Reloads take the same way** if the measurement shows that the user waits less. The goal is under 100 ms.

## Details (proposed by Claude, for review)
- Both backends have one value layout (ADR 0036), but a closure of the interpreter holds a function id and a compiled one a code address and
  an instance key. **A prototype comes first**: does every closure that a running shell holds give its instance, also a closure of a
  polymorphic function? If not, the interpreter notes the type arguments when it makes a closure.
- If the prototype shows that the change in place is not possible, the result is recorded here and the user decides again. The way over a reload,
  which runs `main` a second time, is not taken silently.
- A program that the JIT refuses stays on the interpreter with W0011, as today.
- `kachel inspect` shows the backend that runs and whether a compilation is under way.
- The compiling thread has a low priority, so that the first frames stay smooth on two cores. The memory of the compiler is given back after the change
  (ADR 0058).

## Alternatives
- **The change as a reload:** exists already, but everything that `main` starts would have to be carried over piece by piece.
- **A cache of machine code on disk:** the first start after each change stays slow, and it needs a rule for when an entry is outdated.
- **Only the interpreter:** simple, but slower handlers and animations, and more memory at rest.
