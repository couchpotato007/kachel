# 0035: The Cranelift JIT (M3)

Date: 2026-12-19 · Status: accepted (decided by the user; details marked "Claude" proposed by Claude, accepted by the user 2026-12-20)

## Context
ADR 0003 makes a Cranelift JIT the production backend once the semantics and the first bar are stable. M2 is done, so
M3 builds it. The user reviewed the scope in a grilling session on 2026-12-19. The shell idles at 0.0 % CPU on the
interpreter, so the JIT is not driven by a felt slowness: it is built now because every language feature added later
would have to be ported, and because animations (M5) need it.

## Decision
1. **Scope: the whole language.** The JIT runs `kachel run`, `kachel test`, `kachel render`, headless runs and the
   live shell, including components, `state`, `derived`, bindings, event handlers and hot reload. It is the default
   everywhere; `--backend=interp|jit` selects the backend. There is no mixed execution.
2. **Pipeline.** typed IR → monomorphize → mono IR → closure conversion and RC insertion → low IR → Cranelift. Every
   polymorphic function is fully monomorphized; there is no uniform boxed representation.
3. **Instance cache.** A compiled instance is keyed by a hash of its body, its type arguments and the hashes of what it
   calls. A recompilation (start or hot reload) compiles only instances whose key changed.
4. **Perceus in stages.** Plain RC first, then borrowed parameters, then in-place reuse when the count is 1. All three
   belong to M3: `{p with x = …}` and `xs[i] = v` mutate in place when unshared (SPEC 7).
5. **Same panics.** A panic of the JIT has the same code, message, source location and stack trace as one of the
   interpreter. Panics propagate as a return flag to the boundary, not by unwinding (Claude).
6. **Tail calls (user).** A call in tail position does not grow the stack, in both backends: self-recursion, mutual
   recursion and calls of closures. The JIT uses Cranelift's tail calls (`return_call`, the `tail` calling convention);
   the interpreter a trampoline. A frame left by a tail call is not in a stack trace, in either backend. Tail position
   is defined in SPEC 7 (Claude).
7. **Stack depth.** Calls that are not tail calls count toward the same limit as in the interpreter (20 000 frames,
   E0506). The JIT keeps a depth counter per call and runs program code on its own stack, large enough for the limit
   (Claude: 64 MiB, reserved, not committed).
8. **Overflow checks always on.** There is no build mode without `int` overflow checks. The JIT uses Cranelift's
   overflow-reporting arithmetic and branches to a cold panic path. Benchmarks are measured with the checks on.
9. **No disk cache.** Every start compiles. A cache of machine code on disk may come later if the compile budget is not
   met; it would be a cache, not AOT (ADR 0003).
10. **Hot reload.** Compiled code is reference counted per compilation unit; old code stays alive while closures,
   subscriptions or `state` still point to it. State is handed over by value under the rules of ADR 0034 (amended):
   kept when its path, name and printed type are unchanged, and initialised anew otherwise.
11. **Goals.** fib, n-body and array loops run within 2× of C `-O2`. The sample bar compiles in under 150 ms; a hot
   reload of one changed file in under 100 ms; idle memory is not above the interpreter's (18 MB for the sample bar).
   Amended in #273: the bar of M13 misses this goal. On two cores of an N100 a release build compiles it in 1.0 s; the
   bar of M8 (321 lines instead of 2659, without the packages of the services) takes 60 ms with the same compiler. A release
   build runs without Cranelift's verifier since then (1.21 to 1.02 s, medians of 10). What to do about the rest is #275.
12. **Targets.** x86_64 and aarch64. Automated tests run on x86_64 only.
13. **Code memory (proposed, decided by Claude, for review).** A unit reserves 1 GiB of address space and puts its code there. Its
   functions reach each other with 32 bits, and with a mapping for each piece of code the kernel could put two of them further
   apart, which ended the compile of a running shell with E0026 (#425). A reservation takes no memory. Without one (a limit of
   the address space) the unit falls back to single mappings.

## Consequences
- Every language feature exists in two backends; the interpreter is the differential-test oracle (ADR 0003, amended).
- Tail calls change the semantics for the interpreter too; programs that hit E0506 through deep tail recursion now run.
- New agent interfaces (ADR 0010): `kachel dump`, `kachel bench`, `--backend`, and a diagnostic for a backend
  mismatch (SPEC 11.3).

## Amendment (2026-12-20, decided by the user): the speed goal of M3
After the optimisation rounds of #73 and #83 (ADR 0057) the JIT runs the array loops at 4.1× and n-body at 5.1× of C
`-O2`, and fib at 1.76× of C `-O1` (at `-O2` gcc turns fib's two recursive calls into one call and a loop). The user
loosened point 11 for M3: n-body and the array loops must not be above 6× of C `-O2`, fib not above 2× of C `-O1`
(its `-O2` ratio is reported). The 2× goal for n-body and arrays is kept as later work (#85); the profile of ADR 0057 (spills around calls, the array header reloaded at each access)
is its starting point. The compile, reload and memory goals are unchanged.

## Amendment (#277): the default shell starts on the interpreter
Point 1 ("no mixed execution") holds for a program run with `--backend=jit` or `--backend=interp`. Without a flag, a shell starts on
the interpreter and changes to compiled code in place once the compile is ready (ADR 0110). A program that is no shell keeps the JIT.

## Pointer (#282): reloads of the default shell
A reload of a default shell now starts on the interpreter and changes to the JIT in place, except when a kept state reaches a
closure (ADR 0110, "Reloads (#282)"). Its first frame comes at 114 to 135 ms in the median (the JIT-only reload before: 229 to 296 ms).
