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

## Layout details (M3-04)
Crate `kachel-rt` (layout, heap, owned value, native calling convention) and `kachel-ir::rt_conv` (the conversions
from and to `Value`). Nothing uses the layout yet: the interpreter, the natives and the JIT move to it in later tickets.

### Words
A value is a sequence of 0..n 8-byte words (`u64`). Each type has a `Layout`: its words and, per word, whether it is a
heap pointer (needs retain/release). It is computed from a concrete `kachel_sema::Ty` (`Layout::of`).

| Type | Words | Notes |
|---|---|---|
| int, Duration, Time | 1 | i64 |
| float, Length | 1 | f64 bits |
| bool | 1 | 0 or 1 |
| Color | 1 | RGBA in the low 32 bits, R in the lowest byte |
| unit | 0 | |
| Range | 2 | start, end |
| str, array, map, Regex, function values (closures) | 1 | heap pointer |
| enum, all variants without payload | 1 | tag, unboxed |
| enum, some variant with payload | 1 | heap pointer (header, tag word, payload words of that variant), fieldless variants included |
| tuple, record with total <= 4 words | sum | unboxed, items inline in order; record fields in label order |
| tuple, record with total > 4 words | 1 | heap pointer, the words of the items inline after the header |

Unboxed threshold: 4 words (32 bytes), counted over the items' layouts, so a boxed tuple nested in another counts as
one word. Nested unboxed tuples and records are flattened inline.

### Heap objects
Header = 2 words, `#[repr(C)]`, at the start of every heap object: word 0 holds `rc: u32` (non-atomic, single-threaded
runtime) and `kind: u16` (`ObjKind`: Str, Array, Map, Closure, Variant, Boxed, Opaque) and `flags: u16` (0 for now);
word 1 is `&'static Descriptor`. `rc` starts at 1; `retain` increments; `release` decrements and on 0 releases the
contents and frees the memory. A `Descriptor` says for each part of the body (payload fields, boxed fields, closure
environment, array element, map key and value) its type and its pointer mask. Descriptors are interned, one leaked
value per distinct shape, so release is generic.

Bodies:
- Str: word 2 length, UTF-8 bytes from word 3.
- Array: word 2 length, word 3 capacity (= length), word 4 pointer to a separate element buffer.
- Map: word 2 a pointer to a `Vec` of entries (key words, value words) in insertion order.
- Closure: word 2 code pointer (0 until the JIT fills it), word 3 function id, environment from word 4. A top-level
  function used as a value is a closure with an empty environment.
- Variant: word 2 tag, payload from word 3.
- Boxed: the tuple or record words from word 2.
- Opaque: word 2 a pointer to a `Box<dyn Any>` (the compiled regular expression, for now).

### Native calling convention (for both backends)
`extern "C" fn(ctx: *mut RtCtx, args: *const u64, ret: *mut u64) -> u32` (`NativeFn`).
- `args`: the arguments' words concatenated in order (unboxed tuples and records flattened); borrowed: the callee
  retains what it keeps.
- `ret`: the caller provides room for the result's words; the result is owned by the caller.
- Return 0 (`OK`) or 1 (`PANIC`). A panic is stored in `RtCtx` (code, message, file, span), which the backends turn
  into their usual panic (ADR 0039 flag for the JIT).
- `RtCtx` is `#[repr(C)]` and starts with the panic flag byte `panicking`, as the JIT context of ADR 0039.

### Rust API
- `Layout`, `Decls` (the one fact the layout needs from the program: whether an enum has a variant with payload),
  `Descriptor`, `ObjKind`, the constructors and accessors of the objects, `retain`/`release` (unsafe), `Owned`
  (words plus layout; dropping it releases its pointer words), `RtCtx`, `RtPanic`, `NativeFn`.
- A live-object counter (`live_objects()`, a thread-local count) so tests can assert that nothing leaks.
- `kachel-ir::rt_conv`: `to_rt(&Value, &Ty, &Program) -> Result<Owned, Unsupported>` and
  `from_rt(&Owned, &Ty, &Program) -> Result<Value, Unsupported>`. A value that the layout does not cover yet (builtins,
  elements, signals, control-flow regions) is `Unsupported`.

### Decisions taken while implementing (where the notes did not fit the code)
- **Enum payloads have no static type in the program.** `Program::enums` keeps only the payload counts, so a variant
  object's payload types and a closure's environment types are taken from the values (`infer`) and stored in the
  object's descriptor; `from_rt` reads them back from there. An empty array or map infers the unit type as element and
  key/value type: it has no words, and it holds nothing. Only the enum's "has payload" fact comes from the program.
- **Maps** store their entries in a `Vec` in insertion order and compare keys structurally on the words (pointer words
  by header kind). The `IndexMap` of the notes becomes a hash index when the natives move to the layout (M3-07).
- **Function values** convert to closures with an empty environment, as the notes say, so a `Value::Function` reads
  back as a `Value::Closure` with the same function id. Callers ported in M3-07 must treat both alike.
- **Panic in `RtCtx`** carries the code, the message, the file and the span; the stack is not part of it yet.
- Test coverage: every value kind of the table round-trips, each with the layout check and the live-object counter back
  at its start (`kachel-ir` `rt_conv` tests); the layout table and the release of each object kind are tested in
  `kachel-rt`.

### Open point for M3-08 (#58)
The interpreter's polymorphic code (a function over `a`) has no concrete type at runtime. How it obtains the concrete
types for the layout (monomorphization in the mono IR, or type descriptors passed at run time) is decided in M3-08,
not here. Until then `to_rt` and `from_rt` take the concrete type from the caller.
