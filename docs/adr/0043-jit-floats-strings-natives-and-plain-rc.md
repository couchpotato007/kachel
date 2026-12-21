# 0043: JIT floats, strings, natives and plain reference counting (M3-11)

Date: 2026-12-20 · Status: accepted (proposed by Claude, accepted by the user 2026-12-20)

## Context
ADR 0039 compiles integers, bools and unit. M3-11 (issue #61) adds the rest of the value types the runtime needs to run
typical programs: floats, strings, the natives of the standard library and loops. Three choices need a record: how the
JIT represents floats and strings, how compiled code calls the natives of `kachel-rt`, and how strings are freed. The
interpreter stays the oracle for all of them (ADR 0035).

## Decision
1. **Floats.** A `float` is an `f64` in Cranelift. The operators follow the interpreter exactly: `==` and `!=` use IEEE
   comparison; `<`, `<=`, `>` and `>=` use the order of ADR 0015 (NaN is the greatest value, -0.0 is less than 0.0),
   computed by the helper `kachel_jit_float_order` for the mixed cases. `%` is Rust's `%`, computed by
   `kachel_jit_fmod`. `float(int)` is `fcvt_from_sint`. `int(float)` truncates with `fcvt_to_sint_sat` after a check:
   a NaN or a value outside `[-2^63, 2^63)` panics with E0507, as in the interpreter. A global of a float is stored as
   its bits in the globals array.
2. **Strings and machine words.** A `string` is an `i64` word: a pointer to an `RtStr` owned by the runtime, or 0 for
   an unset slot. Literals are interned once when the program is compiled and held by the `Tables` of the compiled
   program, which releases them on drop. Concatenation and interpolation call runtime helpers that build a new string.
3. **Natives.** A native of `kachel-rt` (`NativeFn`, ADR 0036) is called through the stable ABI
   `(ctx, tys, args, ret) -> u32`, where `tys` is the list of `TypeInfo` values the interpreter would pass, computed by
   `kachel_ir::native_type_args` with the same rule (solved type variables first, then the result type, then the
   parameter types). The return code 1 means the native panicked; the JIT then calls `kachel_jit_native_panic(ctx, site)`
   and takes the panic path of ADR 0039, so a native's panic looks like the interpreter's.
4. **Plain reference counting (stage 1 of ADR 0035).** Every string value an expression yields is owned by that
   expression. A read of a local, a global or a literal retains the string; a native, `print` or a comparison releases
   the strings it borrows; a `let` or an assignment releases the string the slot held before; an expression statement
   releases the string it drops. Parameters and `let`-bound strings are released when the function leaves: every
   return, panic and tail call jumps to an exit block (a tail call through a block of its own) that releases the owned
   slots first. Strings held by an expression that a panic or a return leaves behind are released where the control
   flow leaves them (`pending`). Globals are released when a run ends, on both the normal and the panic path.
5. **Loops.** `while` is a header (the condition), a body that jumps back, and an exit. `break` and `continue` jump to the
   exit and to the header, after releasing the temporaries of the loop body. A `var` is a slot assigned with `Stmt::Assign`.
6. **Leak test.** The runtime counts its live objects per thread (`live_objects()`). The leak tests run programs with
   strings, interpolation, natives, a tail-call chain, a global and a panic midway, and assert that the run ends with no
   live object and that the compiled program leaves none after it is dropped. Disabling the release of the owned slots
   makes them fail; this mutation check was run once and reverted.
7. **Not in this ticket.** Cycle collection, reference counts on the stack and the optimisations of ADR 0035's later
   stages stay out. Plain counting is enough for the leak tests and the goldens; the counts are not a language feature.

## Consequences
- The JIT's unsupported list (`tests/golden/jit_unsupported.txt`) goes from 119 to 106 cases in this ticket. The
  remaining cases need records, options, shells, `try`, `for` and the other constructs of later M3 tickets.
- The dump goldens change with the exit blocks: the panic paths jump to a shared exit instead of returning inline.
  The shapes are code generation, not behaviour; the goldens record the new shape.
- A string that a program keeps in a global lives until the run ends, as in the interpreter.
- A tail call releases the owned slots of its frame before it calls, so the callee's panic flag reaches the caller
  exactly as before.
