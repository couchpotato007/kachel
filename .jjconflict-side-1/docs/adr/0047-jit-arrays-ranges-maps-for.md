# 0047: Arrays, ranges, maps and `for` on the JIT (M3-15)

Date: 2026-12-20 · Status: accepted (proposed by Claude, accepted by the user 2026-12-20)

## Context
ADR 0036 fixes the layout of arrays (an object with length, capacity and an element buffer) and of maps (an object with
its entries in insertion order). ADRs 0043–0046 brought floats, strings, natives, tuples, records and enums to the JIT.
Issue #65 (M3-15) brings arrays, ranges, maps and `for` to the JIT, with the M1-10 goldens as the acceptance. The
interpreter stays the oracle (ADR 0035). Destructuring items follow ADR 0028.

## Decision
1. **Array literals** are built by one runtime helper, `kachel_jit_array_new`, which takes the element words from a stack
   slot and moves them into the array. The elements are held while the later ones are evaluated.
2. **Indexing** is inline: the base is held while the index is evaluated; the bounds check is an unsigned compare of the
   index with the length (a negative index is out of bounds). A failing check calls `kachel_jit_index_panic`, which
   raises E0503 with the interpreter's message, and the panic site is the index expression. The element's words are
   loaded and retained, and the base is released.
3. **Ranges** are two words. `for` over a range is an inline counting loop; the count is computed in wrapping
   arithmetic, so the extreme bounds iterate correctly.
4. **`for` over an array** iterates by index. The loop holds a reference to the array, so its length is read once and
   a change of the variable inside the body copies the array first. **`for` over a map** reads entries through
   `kachel_jit_map_item`, in insertion order. Each item is matched against the pattern (ADR 0028) and then released;
   `continue` goes to the increment, `break` and the normal end to the exit, which releases the iterated value.
5. **`Stmt::Update`** (`xs[i] = v`, `r.f = v`, nested paths) is one helper, `kachel_jit_update`. It evaluates the value
   first, reads the indexes, and calls the interpreter's own `Owned::check_path` and `Owned::set_path`: all bounds are
   checked before anything moves, each shared object on the path is copied and each unshared one is changed in place,
   and the replaced words are released. A failing check raises E0503 at the assignment, as the interpreter does.
6. **`xs = append(xs, v)`** on a variable moves the variable's reference into `kachel_jit_push`, which grows the array in
   place when it is unshared and copies it otherwise. The loop stays linear. An empty array made by a generalised
   literal (`let nothing = []`) takes the element type of the append that uses it, since it has no elements to change
   (the interpreter's retype, ADR 0036 G4).
7. **Native calls of `std/array` and `std/map`** go through the native ABI like the other natives. Their type arguments
   come from the mono program: `ExprKind::Native` carries `tys`, the type arguments solved from the generic argument
   types of the intrinsic's wrapper against the concrete ones (`native_type_tys`). Without them the JIT could not recover
   the order of the type variables (`map.from` and the array natives read their key and value types from `tys`).
8. **Plain reference counting (ADR 0043)**: each new counted word is owned by the expression that yields it, as for
   strings; the leak tests (`crates/kachel-jit/src/source_tests.rs`) run Kachel source and assert that the run leaves the
   object count as it found it: arrays grown in a loop, nested arrays, arrays of records and closures, maps with closures
   in their values, ranges with `break` and `continue`, an early `return` out of a `for`, updates of shared and unshared
   arrays, and a panic in a loop body.
9. **Mutation check**: skipping the release of the iterated value at the exit of `for` made the loops leak test fail
   with objects left alive; the mutation was reverted.

## Deviations (accepted by the user, coordinator's message)
1. The brief says the native `append` grows in place when the array is unshared. It does not: `natives::builtins::append`
   copies. The in-place route is therefore its own helper, `kachel_jit_push` (point 6).
2. Native type arguments are recorded on the node by monomorphization (point 7). This changes the shape of
   `ExprKind::Native` in kachel-ir; the interpreter ignores the new field.
3. `Stmt::Update` runs the interpreter's `Owned` path through one helper instead of inline copy-on-write code (point 5).

## E0017 fixtures move to the next unsupported construct (decided by the user, 2026-12-20)
`run/backend_both_unsupported` and `run/backend_jit_unsupported` tested the refusal mechanism of E0017 with an array
print as the unsupported example. Arrays run on the JIT from this ticket on, and the M1-10 goldens need `print` of
arrays, so the example moved. Their `hello.kl` is now a component (`component Hello()` with a `Text`), which the JIT
refuses until M3-19; their expected output was blessed by hand, and the rest of each fixture is unchanged. At M3-24,
when the interpreter becomes the oracle only, these fixtures need a test-only refusal (a switch that makes the JIT refuse
a construct for the test), because by then no construct may remain that the JIT refuses by design.

## Consequences
- `tests/golden/jit_unsupported.txt` goes from 64 case lines to 42. The M1-10 goldens (arrays, ranges, maps, `for`,
  indexing with E0503, place assignment, `append` copies, `std/array` and `std/map`) now pass on the JIT.
- The 100 000-append loop takes about 0.05 s on the JIT in a debug build (0.35 s in the interpreter). Two Rust tests in
  `kachel-cli/tests/array_growth.rs` check it on both backends with a two-second bound.
- Still on the JIT's unsupported list, for later tickets: components and elements (M3-19), the services and the JSON,
  regular-expression, process and time natives, and the other goldens listed in `jit_unsupported.txt`.

## Not in this ticket
- Hash indexes for maps (the natives search linearly, as before).
- In-place reuse of a boxed record in `with` and of an updated array beyond the appends (M3-17).
