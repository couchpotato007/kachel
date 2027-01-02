# 0042: Tail calls and the stack limit in both backends (M3-10)

Date: 2026-12-20 · Status: accepted (proposed by Claude, accepted by the user 2026-12-20)

## Context
ADR 0035 points 6 and 7 and SPEC 7 ("Tail calls") make tail calls guaranteed in every backend and fix the stack limit
(20 000 frames, E0506). ADR 0039 chose the `tail` calling convention for compiled Kachel functions and left the depth
counter and the program stack to issue #60. This ADR records the details that those texts did not fix.

## Decision
1. **Tail position is decided once, in the lowering.** `ExprKind::Call` has a `tail` flag. The lowering sets it for the
   body of a function, lambda, test and initializer; for the tail of a block in tail position; for the branches of an
   `if` and the arms of a `match` in tail position; and for the operand of `return` anywhere. Every other sub-expression
   is not a tail position. The derived thunks and the prop closures of elements are synthetic closures and are not tail
   positions either (a conservative choice). Both backends read only the flag.
2. **Only calls of Kachel functions and closures are tail calls.** An intrinsic has no frame of its own (it has no
   source location) and is called as an ordinary call, in both backends, as M1 ticket #13 defines its panics.
3. **Interpreter.** A tail call evaluates its arguments, then returns `Flow::TailCall` to `invoke`. `invoke` runs the
   callee in the frame of its caller: the frame is popped and the callee's frame pushed, and the loop repeats. The
   depth check happens once, on entry of a non-tail call.
4. **JIT, direct calls.** A tail call of a Kachel function is `return_call` with the `tail` convention (ADR 0039, point 4).
   The callee's panic flag is checked by our caller, which is the one that receives the return. Closure calls in tail
   position will use `return_call_indirect` the same way; that is M3-12.
   Cranelift's x86_64 tail calls need frame pointers, so `preserve_frame_pointers` is set in the JIT's flags.
5. **JIT, depth.** `JitCtx` has a counter `depth` (zero at the start of each run). A non-tail call site adds one, checks
   the result against `MAX_DEPTH` (cold path: E0506 at the call, with the frame of the current function; callers add
   their frames as for any panic), calls, and removes one. Tail calls do not touch it. This gives the interpreter's
   count: the interpreter panics when the stack holds `MAX_DEPTH` frames before a push.
6. **Program stack.** `kachel-jit` runs compiled code on a thread with a 64 MiB stack (`Builder::stack_size`; the OS
   commits pages as they are used). The caller waits for the thread, so the borrowed program and output are used by one
   thread at a time.
7. **Shared code.** `MAX_DEPTH` and `shorten_overflow` are public in `kachel-ir`; both backends use them, so an E0506
   trace is shortened identically.
8. **Traces.** A frame left by a tail call is not in a trace, in either backend. The trace of an existing golden that
   contained such a frame changes for that reason; the goldens are listed here:
   - `tests/golden/run/assert_json`: `main` ends with `check(-1)`, a tail call. Its trace now has `check` only.
   No other existing trace golden moved.

## Consequences
- A tail-recursive countdown of 10 000 000 and mutual tail recursion of depth 1 000 000 run on both backends. The
  interpreter needs about 100 s for the countdown in a debug build, so those two cases are ignored in the debug
  test build (`crates/kachel-cli/tests/tail_calls_large.rs`, run with `--release -- --ignored`).
  Release times on this machine: countdown 10 000 000 interpreter 5.9 s, JIT 0.01 s; parity 2 x 1 000 000 interpreter
  1.2 s, JIT 0.006 s.
- The depth-100 000 versions of the same programs are golden cases, so the default test run covers tail position.
- The `kachel dump --stage=clif` goldens (`dump/clif_fib`, `dump/clif_fib_json`, `dump/clif_function`) are expected to
  change with code generation; they were re-blessed for the depth counter, and the rest of the golden suite did not move.
- Every non-tail direct call of the JIT pays one load, one add, one compare, and two stores. The counter is part of the
  CLIF of every function that calls another one without a tail call.
