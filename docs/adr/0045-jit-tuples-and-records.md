# 0045: Tuples and records on the JIT (M3-13)

Date: 2026-12-20 · Status: accepted (proposed by Claude, accepted by the user 2026-12-20)

## Context
ADR 0036 fixes the runtime layout of tuples and records: a tuple or record of at most `UNBOXED_WORDS` (4) words is passed
unboxed, its items' words inline in order (record fields in label order); a larger one is one pointer to a boxed object.
ADR 0043 made the JIT hold values as machine words, with plain reference counting. Until M3-13 the JIT refused tuples and
records, and the M1-06 goldens (row polymorphism, tuples, record update and patterns) were on its unsupported list. Issue
#63 (M3-13) brings them to the JIT. The interpreter stays the oracle.

## Decision
1. **A value is its words.** A value of a tuple or record is the sequence of its layout's words (ADR 0036), each one
   Cranelift value of the word's machine type (int, float, bool, or a counted pointer). A nested unboxed tuple or record is
   flattened inline. A function takes and returns its parameters' and result's words as separate Cranelift parameters and
   results (the `tail` convention allows several results). The entry shims and the closure adapters pack the words into
   memory: a shim stores its result words at a buffer of the caller (at most four, since a larger value is boxed), an
   adapter takes the argument words from the `args` array and stores the result words in `ret`, as ADR 0036 says for
   natives.
2. **A boxed value is one pointer.** A tuple or record of more than four words is one counted pointer to a `Boxed` object
   of the ADR 0036 layout, built by the runtime helper `kachel_jit_boxed_new` from the words of a stack slot and a site table
   of the item layouts (the references of the words move into the object). Reading an item of a boxed value loads its words
   from the object.
3. **Field access on the concrete type.** A field or item is found by its word offset in the record or tuple type, which
   the monomorphized body has; there is no dynamic lookup. The access retains the words it returns and releases the
   value it reads from (owned temporaries are released by the expression that holds them).
4. **`{r with ...}` builds a new value.** The base is evaluated first, then the new fields in source order. The result is a
   new aggregate (unboxed: the words; boxed: a new object). The unchanged fields are retained for the copy and the base is
   released. In-place reuse stays M3-17.
5. **Destructuring** `let (a, b) = t` and `let {x = y} = r` use the lowering that exists: a temporary `let`, then one
   `TupleItem` or `Field` per name (`kachel-ir::lower::destructure`). No new IR.
6. **Natives.** A tuple or record argument contributes its words to the `args` array, one group per argument, and the
   result's words are read from `ret`, as the native calling convention says (ADR 0036). Printing a value that is not an int
   or a bool calls `kachel_jit_print_words` with the value's words and its interned type.
7. **Globals take as many words as their value.** The globals array is laid out by `GlobalLayout` (the first word of each
   global, computed from the initializers' types). The shim of an initializer stores its value's words straight into the
   global's words.
8. **Plain reference counting (ADR 0043).** Every counted word is treated as a string: an expression owns the words it
   yields; a read retains the counted words; a `let`, an assignment, a `print`, a native, a field access and a `with` release
   what they consume; owned slots are released at every exit, panic paths included. Closure environments take one part
   per captured value, with the pointer mask of its words.
9. **Cached code and the globals.** Cached code reads globals at their words, so the cache keeps the bases it was compiled
   with, and a compilation clears the cached code when a global it may read has moved (the prefix of the bases differs).
   A global added at the end moves nothing.

## Consequences
- `tests/golden/jit_unsupported.txt` goes from 91 to 80 case lines. Removed: the seven M1-06 cases (`run/tuples`,
  `run/records_rows`, `run/record_update`, `run/record_pattern`, `run/record_punning`, `run/annotation_open_row`,
  `run/alias_structural`), and four cases that now match without a change of their goldens (`run/alias_qualified_pkg`,
  `run/annotated_generic_functions`, `run/generic_lambda_words`, `run/newline_before_paren`).
- No expected output moved. The dump goldens (ADR 0042) are for `fib`, which has no aggregates, so their CLIF is unchanged.
- The shim's signature is `(ctx, out)`; the runtime's `call_shim` passes a buffer.
- The leak tests (`kachel-jit`) cover: a program with records of five words (boxed) and two words (unboxed), a tuple nested
  in a tuple with a boxed record inside, `with` updates of both kinds, a closure that captures a record, a function that
  takes and returns aggregates, and `print` and `show` through natives; a panic midway with boxed and unboxed values in the
  frame; and a closure called from Rust with a boxed tuple and a pair, which owns the objects it passes. The mutation check
  (skipping the release of the base in a field access) made the first leak test fail; it was reverted.

## Not in this ticket
- `==`, `<` and the other comparisons of tuples and records, arrays and maps, `Stmt::Update` (a field assigned in place),
  enums, and `match` stay unsupported on the JIT (their tickets are later M3 tickets).
- In-place reuse of a boxed record in `with` (M3-17).
