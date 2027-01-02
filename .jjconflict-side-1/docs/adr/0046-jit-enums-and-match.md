# 0046: Enums, `match` and `try` on the JIT (M3-14)

Date: 2026-12-20 · Status: accepted (proposed by Claude, accepted by the user 2026-12-20)

## Context
ADR 0036 fixes the layout of enums: a fieldless enum (no variant with a payload) is one tag word; an enum with a payload
variant is one pointer to a variant object (tag word, then the payload words of that variant), fieldless variants
included. ADR 0045 brought tuples and records to the JIT. Issue #64 (M3-14) brings enums, `match`, `try` and the
structural comparison of tuples, records and enums to the JIT, with the M1-07 golden cases as the acceptance. The
interpreter stays the oracle (ADR 0035).

## Decision
1. **Layout from the installed program.** The mono program carries the enum declarations (`MonoProgram::enums`, as
   `Program::enums`). The JIT installs them (`kachel_ir::install_enum_defs`) on the thread that compiles and on the thread
   that runs the code, since the runtime's layouts and `show` read the installed table. A `Ty::Enum` has one word: an
   uncounted tag when no variant has a payload, else a counted pointer.
2. **Variant construction at the concrete enum type.** A variant expression's payload types are the enum's payload types
   with its parameters replaced by the type arguments of the expression's type (`subst::close`). A fieldless enum is its
   tag word; otherwise `kachel_jit_variant_new` builds the variant object from the payload words, which move into it
   (the references are not retained again).
3. **`match` is a chain of tests, in source order.** Each arm is compiled in turn: its pattern is a chain of tests that
   falls through to the next arm on failure (`pattern`), then its guard, then its body. There is no decision-tree
   optimisation. Tests: the tag of a variant (read from the object only after the tag test, since another variant's
   payload may be shorter), an int or bool by its word, a string by `value_ops::eq` (`kachel_jit_equal`, borrowed).
   Tuple, record and variant sub-patterns recurse on the words of their parts (`fields_of`, `payload_words`), so nested
   patterns need no new IR.
4. **Bindings retain what they bind.** A `Bind` retains the words and stores them in its slot with `store_slot`, which
   releases what the slot held before (a `match` in a loop runs again). A binding made before a failed guard or a later
   sub-pattern is released with the slot, at the next store or at the function's exit.
5. **Ownership of the scrutinee.** The scrutinee is held (pending) while the arms run, so a return, a `break` or a panic
   in an arm releases it (`release_pending`). A normal arm releases it when its value is ready.
6. **Guards** are evaluated after the pattern, on the bindings; a false guard continues with the next arm.
7. **Fallthrough traps.** Sema checks exhaustiveness, so no arm can fall through. The JIT traps there (an internal error,
   as an unreachable block of the code). See the deviations for the interpreter.
8. **Tail calls in arms.** An arm in tail position is compiled as any tail expression: a call in it is a `return_call`
   (or `return_call_indirect`), so a recursion through a `match` arm does not grow the stack. Golden `run/tail_match_deep`
   (100 000 calls) passes on the JIT.
9. **`try`** is an ordinary enum operation: when the operand's tag is `ok_tag`, the payload (retained) is the value and
   the operand is released; otherwise the operand's words leave the function through the exit block, as the interpreter
   returns the value at the function's return type (the words are the same). Only enums and `return` are needed, so it
   is done here, not left for M3-16.
10. **Structural `==`, `!=`, `<`, ... on tuples, records and enums.** Both operands are evaluated and held, their words
    are stored in stack slots, and one helper (`kachel_jit_equal_words`, `kachel_jit_order_words`) calls
    `kachel_rt::value_ops::eq`/`order` with the operand's `TypeInfo` (ADR 0015 order: enums by the declaration order of
    the variant, then the payload). The operands are released after the call. Scalars keep their inline code.
11. **`Option`, `Result` and the other prelude enums** are ordinary enums; nothing else is special in the JIT.

## Consequences
- `tests/golden/jit_unsupported.txt` goes from 80 case lines to 64 in this ticket, through the tuples, enums and `match`
  work: `run/async_prelude`, `run/enum_first_class`, `run/float_equality`, `run/recursive_eq` and `run/show_nested` (the
  structural comparison and enum values), and `run/enum_generic_tree`, `run/enum_qualified_pkg`, `run/enum_shape`,
  `run/generic_enum_words`, `run/match_guards`, `run/match_literals`, `run/match_redundant_arm`,
  `run/nontail_try_overflow`, `run/tail_match_deep`, `run/try_option` and `run/try_result`. No expected output moved.
- The JIT leak tests (`kachel-jit`) cover: an enum with payloads of a string, an int and a boxed record, matched in a
  block with guards, bindings, a record pattern, a nested tuple pattern and a failing guard, and structural `==` and `<`
  on enums; `try` on `Option` that returns `None` and carries `Some`; and a panic in a match arm with objects in the
  frames. A min and max of enums and tuples agrees with the interpreter. Mutation check: skipping the release of the
  scrutinee in an arm made the first leak test fail (5 objects left); the mutation was reverted.

## Deviations
- **Fallthrough is not a Kachel panic.** The brief asks for the interpreter's exhaustiveness panic. The interpreter has
  none: its `match` evaluation is `unreachable!` after a sema-checked exhaustive match. The JIT traps at the same point,
  which is the same outcome for checked programs; no message exists to copy.
- **Still listed on the JIT** (not enum work): `run/std_option` and `run/std_result` need the `panic` built-in (the library panics).
- **Built-in `panic`, arrays, maps** are out of scope for this ticket.
