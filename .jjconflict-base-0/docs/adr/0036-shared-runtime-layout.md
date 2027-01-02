# 0036: One runtime value layout for all backends

Date: 2026-12-19 · Status: accepted (decided by the user; layout details proposed by Claude, accepted by the user 2026-12-20)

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
`extern "C" fn(ctx: *mut RtCtx, tys: *const &'static TypeInfo, args: *const u64, ret: *mut u64) -> u32` (`NativeFn`).
(Amended in M3-05: `tys` was added, see "Natives (M3-05)".)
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

## Natives (M3-05)
The natives of the standard library that run on the layout live in `kachel-rt::natives`: math and float, the builtins
(`Len`, `Show`, `Int`, `Float`, `Px`, `Ms`, `Append`, `Range`, `Sort`, `Min`, `Max`), `std/str`, `std/array` and
`std/map`. The interpreter converts at the call boundary (`kachel-ir::natives::call`): the arguments to words, the
native, the result back to a `Value`.

- **Type arguments are in `tys`.** `tys` holds one `&'static TypeInfo` per type variable of the intrinsic, in the order
  of its signature (`Map` takes key then value, `Array` takes the element type). `TypeInfo` is interned per concrete
  type (`kachel_rt::type_info`) and carries the type and its layout. The interpreter solves the variables from the
  argument values: the wrapper's parameter types are the patterns, `natives::solve` binds them against the values.
  Empty arrays and maps have no element: they bind to `HOLE`, which has no words and never changes a layout.
- **Enums are installed per thread.** `install_enums(&[EnumDecl])` (called by `Session::new`) gives the runtime the
  variant layout that `TypeInfo` needs. It is the same data as `Decls`.
- **Callbacks.** `sort_by` calls its comparison closure through `RtCtx::call` (`CallHook`), which the interpreter
  installs for the duration of the call. The hook gets the closure word, the signature (`[a, a, bool]`), the argument
  words and the result words. A panic inside the closure is returned as the native's panic. A builtin passed as a
  callback is not supported and panics as an internal error.
- **Builtins as values.** A builtin used as a value is a closure whose function id is `BUILTIN_BASE + builtin`, so
  `show(print)` and similar still round-trip (`rt_conv`). Only the natives that run in the runtime take this path;
  `Print`, `Assert` and `Panic` stay in the interpreter.
- **Panics.** A native raises through `RtCtx::raise(code, message)`. The interpreter attaches the span and the stack
  with `machine.fail`. `slice` and `repeat` panic (E0503, E0501) as before.
- **Strings, arrays and maps keep the old rules.** Indexes and lengths count scalar values. `sort_by` is the stable
  merge sort of the interpreter with the same comparison order. Map keys are found by `value_ops::eq`. Map operations
  are linear until the hash index comes with M3-07.
- **Shared value code.** `show`, `eq` and `order` on words are in `kachel_rt::value_ops`; the interpreter's `show` and
  comparisons call them through `natives::show_value` and `natives::order_values`. `time::show` moved from `kachel-ir`
  to `kachel-rt`.
- **Debug check.** Each native call asserts in debug builds that it leaves the live-object count as it found it, apart
  from its result.
- **Known deviations and costs.**
  - `xs = append(xs, v)` keeps an interpreter fast path (`append_to_self`): the local is still a `Value`, and the native
    only returns a copy, which would make an array-building loop quadratic. The native path covers every other
    `append`. Removing the fast path needs locals in the layout (M3-08).
  - Other `append` calls and comparisons copy their operands per call. This is a slowdown until M3-08.
  - `Native::Float`, `Math`, `Str`, `Array` and `Map` are no longer reachable from the interpreter's own code; their
    old `Value` code is deleted.
  - The interpreter's `text` helper stays for `shell.bar` (out of scope until M3-06).

### Open point for M3-08 (#58)
The interpreter's polymorphic code (a function over `a`) has no concrete type at runtime. How it obtains the concrete
types for the layout (monomorphization in the mono IR, or type descriptors passed at run time) is decided in M3-08,
not here. Until then `to_rt` and `from_rt` take the concrete type from the caller.

## Services (M3-06)
The services of M2 run on the layout: `std/json` (encode and decode), `std/re`, `std/time`, `std/proc` (with its sources
and callbacks) and `kachel/niri` (the fake and the socket backend share the values). Shell ops, signals and the UI tree
stay for M3-07. Binding decisions from `0056-service-decisions.md`, with the deviations taken where they did not fit.

- **Builders.** `kachel_rt::build`: `record` (fields by label, in any order), `tuple`, `variant` (tag and payload parts;
  an enum without payload variants is its tag, otherwise a pointer, fieldless variants included), and `tag_of` (the tag
  of a variant by name). They apply the boxing rule once (`aggregate`). The builders take over the references the words
  hold. Every value built from outside data uses them.
- **Type arguments of a native.** `tys` is now: the type variables of the signature, then the result type, then the
  parameter types (all concrete). Natives of a concrete signature (`std/re`, `std/time`, `std/json` encode) read their
  types from there, so they need no prelude lookup. This amends "Native calling convention" above.
- **Regex.** A regular expression is an opaque object that holds `Compiled` (pattern and matcher), which moved to
  `kachel_rt::natives::re`. `RegexObj` is gone. `Compile` returns `Result[Regex, string]` built with `tag_of`.
- **Encode.** `json.encode` is `kachel_rt::natives::json`: it walks the words with the type. The payload types of a
  variant come from its object's descriptor (enums have none of their own). Records skip `None` fields; `Option` is
  recognised by its id: `rt_conv::install` marks the prelude's `Option` with `install_option`, so a user enum of the
  same name is encoded as an ordinary enum.
- **Decode.** The decoder stays in kachel-ir, since it needs the schema. It builds the words of `Result[T, string]`
  from the shapes (`ty_of`, with labels sorted as the checker sorts them) and the builders. The interpreter converts
  the words at the call. A generic enum's `Ty` has no arguments here: its layout depends on its id only.
- **Entry points outside a session.** `decode_props`, `decode_value` and `to_json_value` run before any session in the
  CLI, so they install the program's enums first (`rt_conv::install`).
- **Time.** `format` is `kachel_rt::natives::time`, in the zone of the runtime's clock. The zone is installed per thread
  (`kachel_rt::time::install_zone`) by `Session::new`, as the enums are. `now` stays with the event loop (a source).
- **Deviation: callbacks stay values.** The notes say that the callbacks of `time.after` and `proc.spawn` are kept as
  owned closures. A closure that captures a state cell has a signal in its environment, which `rt_conv` does not cover
  (`Unsupported`): converting it panicked the shell (the inspect test of a timer that writes a removed component). The
  closest rule is taken: both callbacks stay `Value`s in `Action::Once` and `ProcKind::Spawn` until M3-07, when signals
  move to the layout.
- **Processes.** The spec is read from the words of the leading four arguments (`process::arg_types`). Results
  (`result_of`, `done`, `pending`) are words. The cells of the sources hold `Value`s until M3-07; they are converted
  with `rt_conv::value_of`, the one conversion for such entries.
- **Deviation: source identity.** The source registry (`open_source`, `record_source`) still keys on the interpreter's
  argument `Value`s, as it does for `time.now` and the niri sources. Moving it to words needs the signal cells (M3-07).
- **Niri.** The values are records and options of the niri types (`output_ty`, `workspace_ty`, `window_ty`, `source_ty`),
  with the labels in order. The socket backend never touched values, so it is unchanged. Its tests and the fake's pass.
- **Not in scope.** `Shell` ops (`shell.bar`, `each_output` registration), signals and the UI tree (M3-07).

## Signals and UI (M3-07)
Status: accepted (proposed by Claude, accepted by the user 2026-12-20). Binding decisions from `0057-signal-ui-decisions.md`, with the
deviations below where they did not fit the code.

- **Signal handles.** `Ty::Signal` is a runtime-only type (no arguments); the checker never produces it. Its layout is
  one scalar word: the `NodeId` as `generation << 32 | index` (`NodeId::to_word`, `from_word`). Cells are not reference
  counted; the session releases them with their scope, as before.
- **Signal graph.** `Signals<Owned, Panic>`: cells and memos hold `Owned` values, and change detection compares them
  with `Owned`'s equality (`value_ops::eq` under the value's `TypeInfo`). Sources (niri, proc lines, `time.now`) write
  `Owned` directly. The `rt_conv::value_of` entry points marked `M3-07` are gone.
- **Owned.** `Owned` is words plus `&'static TypeInfo`. `Clone` retains the pointers of its words, `Drop` releases them,
  and `PartialEq` compares by type and then by words. `TypeInfo` is interned from the printed type; `type_info_with`
  takes the declarations of a program, `type_info` the installed ones.
- **Elements and regions.** `Ty::Element` is one pointer word to an `Opaque` object holding the Rust `ElementValue` or
  `Region`. Its props and children are `Owned`, and its closures are `Owned` (`element_or_region` reads the object back).
- **Callbacks and source identity.** The callbacks of `time.after`, `proc.spawn` and `shell.each_output`, and the
  source registry, hold `Owned`. Session calls (`call`, `call_closure`) take and return `Owned`.
- **UI tree.** The tree, its props, keys, bindings, state and `for` items hold `Owned`. Scene JSON is produced from the
  words by `to_json_value`, the same encoder the JSON natives use. Surface roots (`SurfaceRequest.root`) are `Owned`.
- **Inspector.** `state.get` reads and `state.set` writes through the state's type: a test checks that the words read
  back as the JSON they were written from.
- **Interpreter boundary.** The interpreter still evaluates with its own `Value`. It converts at its boundary with the
  rt layout (`Machine::owned`, `Machine::value_of`, `owned_args`), each marked `M3-08`. M3-08 removes them.

### Deviations
- **Carried state stays JSON across a reload.** The notes say the carried state is `Owned`. The words of a state depend on
  the layout of the program that made them, and a reload may change that layout while the type text stays the same. So
  `CarriedState.value` stays a JSON value; the type-text check is unchanged. Restoring it goes through the new program's
  type, as `state.set` does.
- **Values without a static type.** An `Owned` made from an interpreter `Value` takes its type from `infer`, because
  the interpreter has no static type at that point. The layout depends only on the outer shape of the value, so the
  words are the same.
- **Element objects hold the Rust description.** The notes say the opaque object holds "the Rust element description".
  It holds `ElementValue` and `Region` directly (not a word-level encoding), with `Owned` parts, since the UI needs
  them as they are.

### Remaining uses of `kachel_ir::Value` outside the interpreter
`kachel-ui` and `kachel-cli` no longer name `Value`. In `kachel-ir`, these still do: the IR constants in `lib.rs` (`Lit`,
`StrPart::Value`) and their construction in `lower.rs`; the native bridge in `natives.rs` (it runs in the interpreter's
evaluation, so it goes with M3-08); and the re-export in `lib.rs`.

## Interpreter (M3-08)
Status: accepted (proposed by Claude, accepted by the user 2026-12-20). Binding decisions from `0058-interpreter-decisions.md`. Steps 1 to 3 are in (G0 to G6 step 3), and G6 step 5 is
described at the end of this section.

- **Function types in the IR.** `Function.ty` is the function's type in the variables its body uses. `EnumDef` keeps
  the enum's type parameters (`params`) and the payload types of each variant (`variants: (name, Vec<Ty>)`). Sema exports
  both (`CheckedEnum.params`, `CheckedEnum.variants`).
- **Deviation: parameter types are recorded in sema.** The notes did not say that a parameter's type is in the model.
  Sema recorded a type only at the first use of a name, so a parameter that is only passed on or never used had no type
  (`Unit`) and its function type lost variables. `check_fn` and `lambda` now record the parameter types at their binding
  nodes. The "Verify first" test (`kachel-ir` `verify_tests`) passes after this change; the sema variable ids were
  consistent, so no stop was needed.
- **Types as keys.** `Ty` derives `Hash`. `TypeInfo` is interned by the type (no formatting).
- **Substitution and instances.** `kachel_rt::subst`: `matches` (one-way, rows included: a row variable takes the fields
  the pattern does not name), `apply`, `close` (unbound variables become `unit`, open rows close), and the thread-local
  instance table `instance(func, σ) -> id` / `instance_of(id)`. Unit-tested. The interpreter does not use them yet.
- **Timing.** The golden suite took 9.7 s before the ticket and 10.1 s after steps 1 and 2 (release not involved).

- **G0 (expand-contract, `0058-step3-plan.md`).** Added `Value::Rt(Owned)` and `Machine::legacy`, which reads it into
  the old variant at the concrete type. Every evaluation result that a site destructures goes through `eval_value`
  (which is `legacy` of `eval`), `Stmt::Update` reads its root through `legacy`, and `rt_conv` takes `Value::Rt` in
  `to_rt` (the words, as they are) and `infer_holes` (the type of the words). Call frames are `CallFrame { func,
  instance, subst }`; a top-level call matches the callee's type against the caller's concrete callee type
  (`callee_subst_in`). Nothing produces `Value::Rt` yet, so the goldens do not move.
  Deviations: `concrete` and `legacy` are free functions over a frame (`concrete_in`, `legacy_in`) with `Machine`
  wrappers only where used, so that the tests need no machine; `Stmt::Update` gained the root's type (`root`); the cache
  of `concrete` waits for its first hot consumer (G1); a closure runs with an empty substitution until G5; the inner
  levels of an update are not normalised (G0 never makes a container of `Rt` values); a signal slot is read as it is (it
  holds a `NodeId`); `callee_subst_in` binds nothing when a type is not a function type (the hand-built IR of the
  `kachel-jit` tests gives calls the type `unit`, sema never does).

- **G1 (scalars, strings, control flow).** Literals, `not`, `neg`, the arithmetic and comparison operators, string
  interpolation, `while`, `if` and blocks produce `Value::Rt`; `let`, assignment, `return` and the tail of a block store
  and pass on what they get without `legacy`. Operators read their operands' words (`eval_owned`: a `Value::Rt` is taken
  as it is, a legacy value is converted once at the concrete type of its expression), and `arith_words` gives the
  result: the operands' own concrete types decide, since every `Owned` carries its type. `concrete_of` borrows the type
  when the substitution is empty. Deviations: the operators dispatch on the operand's type, not on `σ(expr.ty)`, and
  `concrete` is used only for the legacy operands that G2 to G5 will still produce; equality and ordering are
  `value_ops::eq`/`order` on the left operand's type, and `natives::order_values` is removed. The cache of `concrete`
  is not needed: the golden suite took 8.8 s after G1 against 8.84 s before (one run before, three after).

- **G2 (tuples and records).** Tuple and record literals, field and item reads and `with` produce `Value::Rt` through
  `rt::build::tuple`/`record`. `Owned::item`, `field` and `with_field` read by position or label (offsets from the type's
  layout) and update in place: an unshared record is changed, a boxed one only when its object has one reference. A
  destructuring match of a tuple or record reads the words of its scrutinee (`Machine::matches`) and binds each part as
  words; literal and variant patterns read through `legacy`. Deviations: (1) the `(index, value)` selector pair of an if or
  match region was typed `unit`, so the runtime could not build it; `lower.rs` types it as a tuple. (2) A closure keeps the
  substitution of the frame that makes it (the whole σ, not the free variables), and runs with it; without it a tuple in a
  lambda of a generic function had an unsolved type. A closure read from words has an empty σ until G5. (3) A field or item
  read of a legacy base stays legacy: a legacy record can hold a signal handle in a field typed by its value (a component's
  props), and converting it at the field's type is wrong. (4) `Stmt::Update` (`var` field assignment) is not ported: its
  paths mix fields and index steps, so G4 takes them together; its root still goes through `legacy`. (5) New golden case
  `run/generic_lambda_words`, listed in `jit_unsupported.txt` (the JIT has no strings yet). The golden suite took 9.3 s
  before G2 and 9.3 s after (8.9 s in a second run with the new case).

- **G3 (enums and `match`).** Variant construction produces `Value::Rt` at the expression's concrete enum type: the
  builder `rt::build::variant` gets the parts of the arguments (their own words and types). Tag tests, payload binding
  and literal patterns read the words in `Machine::matches` (`Owned::tag`, the new `Owned::payload`, and
  `literal_words_match`); `try` reads its operand's words and returns None or Err at the enclosing function's return
  type (`Machine::returned`); a match yields its arm's words. Deviations: (1) `rt_conv::write` still types a payload from
  its values when the type gives no arguments, and the `rt_conv` tests build payloads that do not match the declared
  types, so the value-based typing stays for the legacy `Value::Variant` producers (natives, JSON) until G6; the
  interpreter never calls it for a variant it builds. (2) The constructor functions of enums had `Unit` as their body's
  type; lowering gives them the enum type. (3) `Owned::payload` reads the parts from the variant object's description,
  so no type of a payload is inferred on read. (4) Golden case `run/generic_enum_words`, listed in `jit_unsupported.txt`
  (the JIT has no strings yet). The golden suite took 8.8 s before G3 and 10.2 s after (one run each; the machine is
  noisy).

- **G4 (arrays, ranges, maps, `for`, indexing, updates, `append`).** Array literals are built by `rt::build::array`;
  an index reads the element's words after the E0503 check. `for` iterates the words of an array (`Owned::element`), of a
  range (its two words) or of a map (`Owned::map_item`, the key and value tuple). Natives and built-ins keep their result
  as words, and take their type variables from the concrete types of the call (the argument expressions and the call),
  not from the values: an empty container has no value to infer its type from. `Stmt::Update` runs `Owned::set_path`: the
  path is checked first (E0503, before anything changes), then each container is made unique (copied when shared), and
  the part under it is moved out, changed and moved back, so an unshared object changes in place at every level.
  `xs = append(xs, v)` grows the array with `Owned::push` (doubling; a buffer is freed with its capacity). `json.decode`
  returns its words. Deviations: (1) `append_to_self` is kept: its shape test (the assignment to the array's own
  variable) is what gives the array one reference, and no liveness analysis exists to do it otherwise; it no longer
  copies. (2) A generalised global (`let nothing = []`) is read at the type of its use (`Owned::retype`: empty arrays and
  maps are rebuilt, tuples and records part by part). Enums keep their words, since the runtime does not know their
  payload types: a generalised `Some([])` read at another element type fails on `append` (an assertion, not a wrong
  value). (3) Layouts close the variables that no argument or result fixes to unit (`closed_of`, as `subst::close`
  does); `concrete_in` keeps the type as it is, as the step-1 tests require. (4) Golden case `run/array_words`, listed
  in `jit_unsupported.txt` (the JIT has no arrays of this kind); `kachel-cli/tests/array_growth.rs` times 100 000
  appends (under 2 s; about 0.4 s in a debug build). Golden suite: 10.07 s before G4, 9.36 s after (one run each).

- **G5 (closures and function values).** A lambda is a closure object whose instance word (after the code word) is the
  id of `(func, σ)`, with σ the creating frame's substitution as G2 keeps it. A top-level function used as a value is a
  closure with an empty environment and the instance its call would make (`callee_subst_in` on its type). A built-in
  used as a value has the code word `BUILTIN_BASE + index` and the reserved instance `rt::NO_INSTANCE`. `closure_new`
  keeps its three-argument form (it gives `NO_INSTANCE`); `closure_with_instance` is the interpreter's. A call of a
  function or a built-in named by the call makes no value. Any other callee is read from its words (`rt_conv::named_of`):
  the instance gives the function and σ, `Owned::captures` the environment. `RtCtx::call` runs a closure object the same
  way; a built-in callback gets the parameter types the native passed. Closures read from words (sources, signals, the
  UI tree) take their σ from the instance table. Closure expressions of bindings, regions and memos are built as words
  (`eval_owned`), and a captured local is kept as words (`capture`); a signal captured by a closure is read by its
  handle (`signal_of`). Deviations: (1) the notes' `sort_by(xs, min)` does not type-check: `sort_by` takes
  `fn(a, a) -> bool` and `min` returns `a`, and no built-in has the callback's shape. The callback path for built-ins
  is implemented but has no golden case. The golden `run/builtin_value_words` covers built-ins as values (a local, and an
  argument of a lambda). (2) The lowering of a closure of a binding or a region (`Lowerer::closure`) types its lambda as a
  function type; it was `unit`, and a closure value now needs its words. (3) A closure keeps the whole σ of its frame
  (as in G2), not the variables its body uses. (4) The interpreter no longer makes `Value::Function` or `Value::Builtin`;
  they stay for the legacy conversions until G6. (5) Golden case `run/builtin_value_words`, listed in
  `jit_unsupported.txt` (the JIT has no built-ins as values). The golden suite took 9.74 s before G5 and 9.61 s after
  (one run each).

- **G6 step 2 (props and enum payloads).** The props record of a component is typed with `Ty::Signal` in each field, in
  the component's function type and in the reads of its `<props>` parameter (`Lowerer::expr_ty`); a call of a function
  from the session passes its words (no `value_of`), so a prop is read from the record's words. The UI tree already
  builds the record with signal words, so it is unchanged. A generalised enum value is retyped at its use: the runtime
  gets the payload types of each enum (`install_enum_types`) and rebuilds the variant with them (`Owned::retype_variant`).
  Golden case `run/generic_global_enum_words` (listed in `jit_unsupported.txt`), unit tests in `kachel-rt` and `kachel-ir`.

- **G6 step 3 (producers and boundary).** Every construct and native emits `Value::Rt`; the `// M3-08:` points and the
  conversions of `Session::call` and `call_closure` are gone; the rt_conv helpers without callers are removed. Deviations:
  (1) `legacy` and `legacy_in` stay with `#[allow(dead_code)]`, and the old variants with them, for step 4. (2) rt_conv's
  value-based inference and legacy writer stay: its tests use them, and the seams fixed for this step keep the tests as
  they are. (3) `MatchPat::Lit` keeps its `Value` constants until M3-09, as the decisions allow. (4) The native operations,
  the call boundary and the pattern matcher changed in one commit: they share the words signatures. Golden suite: 9.80 s
  before this step, 9.1 to 10.2 s after (five runs, the machine is noisy).

- **G6 step 5 (leak test, timing).** `kachel-ir` `leak_tests` runs a whole program through `run_program` (the entry of
  `kachel run` without a shell) and asserts that `live_objects()` is back at its start: one program with arrays grown by
  `append`, records and tuples on both sides of the threshold, closures, enums with payloads, maps and strings, in loops
  and recursion; one that panics in a nested call. Both pass without a fix, so no leak was found. The deletion of `Value`,
  `legacy`/`legacy_in`, `rt_conv` and the IR literals `Lit(Value)`/`StrPart::Value` moves to M3-09 (#59). Golden suite:
  9.73 s now (one run) against 9.7 s before #58.

**Open:** nothing in M3-08 itself; the deletions listed in G6 step 5 are M3-09 (#59).

## Contract (M3-09)
Status: accepted (proposed by Claude, accepted by the user 2026-12-20). Ticket #59 (spec #34).

Removed:
- The interpreter's `Value` enum, `Key`, `Closure`, `Machine::legacy` and `legacy_in`, the value-based conversions of
  `rt_conv` (`to_rt`, `from_rt`, the writer and the reader, `infer`, `fill_holes`) and their round-trip tests
  (`rt_conv_tests.rs`). Every interpreter value is `Owned`. The UI's source of a root prop, `Source::Value`, is
  `Source::Given`.
- `rt_conv.rs` is now `words.rs`: the helpers that stay (`install` of the enums, function and built-in values,
  `named_of`, `HOLE` and `has_hole`, `signal_of`, `element_or_region`, `text_of`, `function_of`, the `owned_*` builders).
- The IR literals: `MatchPat::Lit` holds a `Literal` (int, string, bool) that the interpreter matches against the words;
  `StrPart::Value` is `StrPart::Expr`, since it holds an expression.

Kept on purpose: `ElementValue` (the element description, whose fields are already `Owned`) and the plural names
(`NamedValues`, `PropValues`). `grep -rn Value crates/` shows no Kachel value type; the rest are serde_json's `Value`.

The goldens, the LANGUAGE.md blocks, the sway test and the leak tests pass unchanged. The layout tests of `kachel-rt`
and the word tests of the interpreter remain; only the tests of the conversions went.

Idle memory of the sample bar (headless, `measure.sh`, release build, VmRSS in kB):
- before M3-04 (12af259): 14316, 14416, 14212 (max 14416; re-measured 14380, 14308, 14532);
- after M3-09: 14796, 14888, 14844 (max 14888).

The acceptance "not above the value before M3-04" is not met by about 3 %. M3-09 changes nothing (M3-08 measures the
same). The rise comes from the code of M3-04 to M3-08: about 0.3 MB more code pages of the binary touched at startup and
about 0.1 MB more in the heap arena. No leak (the leak tests pass). Trimming that is open: decision for the user.
