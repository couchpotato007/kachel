# 0039: The JIT crate, its calling convention and the panic flag (M3-01)

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-20)

## Context
ADR 0035 decides that a Cranelift JIT runs the whole language and that its panics look exactly like the interpreter's.
M3-01 is the tracer bullet: integer programs go from the typed IR to machine code, end to end, with the differential
harness that compares the backends. Four details were not fixed by ADR 0035: where the JIT lives, how compiled functions
call each other and Rust, how a panic leaves compiled code, and how a construct the JIT does not compile yet is
reported. This ADR records them. Tail calls (ADR 0035, point 6) come in issue #60; the calling convention is chosen now so
that they need no change of the ABI.

## Decision
1. **Crate `kachel-jit`.** It depends on `kachel-ir` and `kachel-diag` and on the Cranelift crates `cranelift-codegen`,
   `cranelift-frontend`, `cranelift-jit`, `cranelift-module` and `cranelift-native`, all at 0.138.2 (the newest stable
   release whose minimum Rust version the flake's toolchain meets). It compiles `kachel_ir::Program` directly; the mono
   and low IR of later M3 tickets come in front of it. Its API mirrors the interpreter: `run(program, out)` runs `main`
   after the initializers, `run_entry(program, entry, out)` runs one test, and `Compiled::compile(program, entries)`
   compiles once for several runs (`kachel test` compiles the selected tests before it runs the first one).
2. **Errors.** `JitError` is `Panic(kachel_ir::Panic)`, the struct the interpreter uses, or
   `Unsupported { what, file, span }`. Compilation covers everything reached from the initializers and the entries, and
   nothing runs before it has finished, so an unsupported construct is reported before any output. The CLI reports it as
   the driver diagnostic **E0017** "not yet supported by the JIT", located at the construct; the explain text says that
   the error is temporary (M3-24) and that `--backend=interp` runs the program.
3. **Value representation.** `int` is an `i64`, `bool` an `i8` holding 0 or 1, and `()` has no value: a function that
   returns unit has no Cranelift result. Globals live in an array of `i64` in the context (a bool is stored as 0 or 1).
   M3-11 adds `float` (an `f64`) and `string` (an `i64` word): see ADR 0043.
4. **Calling convention.** Every compiled Kachel function uses Cranelift's `tail` calling convention and takes the
   context pointer as its hidden first parameter, followed by its non-unit parameters. Rust never calls a `tail`
   function: for each entry point (each initializer, `main`, each test) the module generates a shim with the default
   (SystemV) convention that takes the context and returns the function's value as an `i64` (0 for unit). `tail` is
   chosen now, so that issue #60 can use `return_call` without a change of the ABI; the shims exist because Rust cannot
   call `tail` functions.
5. **Panic flag.** The context is `#[repr(C)] struct JitCtx` whose first field `panicking: u8` is at offset 0 (a unit
   test checks it). A panic site calls the helper `kachel_jit_panic(ctx, site)`, which records the `Panic` (code,
   message, location, and the first frame, from a table of sites) and sets the flag; the code then returns at once with
   a dummy value. After every call of a Kachel function the caller loads the flag; when it is set, the caller calls
   `kachel_jit_push_frame(ctx, frame)` (the frame table gives the caller's name, file and call span, and whether the
   callee has no source location, which drops the callee's frame as the interpreter does) and returns. The shim returns
   and the run takes the pending panic. The paths are cold blocks. The flag is one load per call and needs no second
   return value, so every function keeps one ABI however many results it has.
6. **Overflow and division.** `sadd_overflow`, `ssub_overflow` and `smul_overflow` branch to the E0501 panic site
   (negation is `0 - x`). A zero divisor is E0502 "division by zero", checked before anything else. `i64::MIN / -1` is
   E0501. `i64::MIN % -1` is 0, as in the interpreter; the remainder is computed with a divisor of 1 in that case, so the
   machine instruction never sees the trapping operands.
7. **Print.** `print` of an `int` calls `kachel_jit_print_int(ctx, v)`, and `print` of a `bool` calls
   `kachel_jit_print_bool(ctx, v)` (`true` or `false`). Both write one line to the run's output, as the interpreter does.
   The bool case is in this ticket because `run/fib` prints a bool; the ticket named only ints.
8. **Supported subset** (M3-01): int, bool and unit values; literals, locals, globals of those types, direct calls of
   top-level functions, the operators above, `if`, blocks, `let`, `return`, `print`. Anything else is `Unsupported`,
   including programs with components (shells). Stack depth (E0506) and tail calls are not here (issue #60).
9. **CLI.** `--backend=jit|interp` on `run` and `test` (default `interp` until M3-24). The golden harness runs each
   `run` and `test` case a second time with `--backend=jit` (cases with a `steps` file or their own `--backend` are
   skipped). The cases the JIT does not pass yet are listed in `tests/golden/jit_unsupported.txt`: a listed case must
   differ on the JIT, an unlisted one must match, and a listed case that matches fails the test until its line is
   removed. Blessing (`UPDATE_GOLDEN=1`) never writes the JIT's output.

## Consequences
- The interpreter stays the oracle: every golden case that the JIT supports is compared with the interpreter's output,
  byte for byte, on both backends.
- Each construct the JIT gains removes lines from `jit_unsupported.txt`; the list is empty at M3-24.
- A bool is an `i8` in the machine, so the globals array holds it widened to an `i64`.
- Helpers are plain `extern "C"` functions that receive the context as a raw pointer; the lifetime of the context is
  erased for them, which is sound because the code only runs inside `Compiled::run`.
- The first cost of a run is compilation of the reached functions: the budget of M3 (150 ms for the sample bar) is
  checked by the benchmark tickets of M3, not here.
