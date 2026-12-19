# 0036: One runtime value layout for all backends

Date: 2026-12-19 · Status: accepted (decided by the user; layout details proposed by Claude for review)

## Context
Today the interpreter's `Value` enum (Rust `Rc`) is the currency of everything that is not the interpreter: the native
functions of the standard library, the signal graph, the UI tree, the event loop, JSON, the inspector. A JIT needs a
fixed memory layout that machine code can read and write. Writing every native twice, or converting values at each
boundary, would double the code or cost time on every call into the runtime. The user wants as much code shared as
possible.

## Decision
1. **A runtime crate `kachel-rt`** defines the one layout of Kachel values in memory, with a C ABI: heap objects start
   with a header (non-atomic reference count, then object kind); strings, arrays, maps, closures and enums with payload
   live on the heap; primitives, tuples and small records are passed unboxed (SPEC 7).
2. **Everything else uses it.** Natives, signals, the UI tree, the event loop, `std/json`, the inspector and hot
   reload work only on this layout. Each native exists once and is called by both backends.
3. **The interpreter is ported onto it**, so that the oracle also tests the runtime. It keeps its own control flow
   (tree walking) but no value type of its own.
4. **Order.** The port is the first ticket after the tracer bullet, before the language is widened in the JIT.

## Consequences
- The largest refactoring of M3; it touches every crate that holds values. Golden tests must not move.
- Unboxed tuples and records need a calling convention for natives that take or return them (fixed in the ticket).
- The memory layout of a type becomes observable to hot reload (ADR 0035, point 10).
