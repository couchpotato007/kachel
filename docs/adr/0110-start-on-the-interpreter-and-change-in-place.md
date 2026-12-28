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

## Answer of the prototype (#281)
**Yes, the change in place works.** The prototype (not merged) ran on the interpreter, compiled the same program before the start and changed at a
given turn of the event loop. Debug build, on the server:

- `examples/bar`: 551 to 555 live closures at turns 1, 2, 5 and 20, each matched to exactly one compiled entry. The change itself took 0.6 to 0.8 ms.
- All 110 `inspect` golden cases with the change at turns 1, 2 and 5: 105, 105 and 93 changed (the others end earlier or run no program), none refused;
  the output, the steps and the expectations were the same as without it.
- Two programs with closures in states, arrays, records, maps and enum payloads, closures of polymorphic functions at two types, a built-in as a value,
  timers and held elements: the same output and trees as on the interpreter alone and on the JIT alone, also for input after the change.
- The bar ended with no live object.

**Type arguments.** The interpreter knows them already: a closure keeps an instance id (`kachel_rt::subst`). Only a built-in used as a value has to note its
type. A list of all live closures costs nothing that can be measured (5 runs each: 2.90 s with it, 2.97 s without it, both 351 MB).

**Where a running shell holds a function value:** callbacks of timers, processes, answers and niri events (`event.rs`), D-Bus watches and calls
(`dbus/watch.rs`), arguments of services, callbacks of windows and bars (`shell.rs`), states and thunks of derived values and bindings (`nodes.rs`), the keys and
bodies of regions, props of elements, the globals, and the kept state of a reload. No place has to be searched: the closure object is
rewritten where it lies, and nothing stores the words of a closure outside of it.

**A function value on the stack:** the change runs at the start of an iteration of the event loop, which is never entered from a handler. So no program code is on
the stack. A reference that is held over the change stays valid, as the object keeps its address.

**Refused by the JIT, so such a program stays on the interpreter:** a polymorphic `let` that a lambda captures, and a dynamic function used as a value.

Not tested by the prototype: a reload into compiled code after the change, `fs.watch`, answers of processes and D-Bus after the change, a release build.

## Design for #277 (decided by Claude, for review)
1. **The program is shared, not checked again.** The names in the IR become `Arc<str>`, so a `Program` can be read by two threads.
2. **The compiling thread hands over by ending.** It makes the monomorphized program, the tables and the code alone and shares only the `Arc<Program>`. The program thread
   takes the result from `join`. Types and descriptors are never freed, so their addresses stay valid; the count of live objects moves with the result.
3. **Every initializer is compiled** (`monomorphize_all_lets`), as the interpreter has run every one, also in later generations of the run: cached
   code and kept closures need the same layout of the globals.
4. **Match first, then change.** Every live closure, every global and every component instance that the interpreter has made needs its counterpart. If one is
   missing, nothing is touched, the generation stays on the interpreter, and a warning with its own code names the function.
5. **Component instances** are translated when they are called. The tree never compares them.
6. **The list of live closures** is kept only while a change can still come.
7. **Which runs change:** a shell started without `--backend`. A program without a shell keeps the JIT. A reload keeps today's way until #282.
8. **A reload during the compilation** cancels it: the thread looks at a flag between two functions, and its result is dropped.
9. **Tests hold the moment** with a switch of the environment: the change at a given turn, or when the inspector asks for it.
