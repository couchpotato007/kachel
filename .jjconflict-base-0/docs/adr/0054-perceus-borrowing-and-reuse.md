# 0054: Borrowed parameters and in-place reuse (Perceus, M3-17, #67)

Date: 2026-12-20 · Status: accepted (proposed by Claude, accepted by the user 2026-12-20)

## Context
ADR 0004 and ADR 0035 point 4 ask for the second and third stage of reference counting: borrowed parameters, and
reuse when a count is 1. The JIT so far does plain RC (ADR 0043): every read of a local retains its counted words,
every local slot is owned and released when the function leaves, and parameters are owned by the callee. Two
operations already work in place when unshared: `xs = append(xs, v)` (ADR 0047) and `place = value`
(`Stmt::Update`, through `kachel_jit_update`, which copies a shared object on the path). `{p with x = ...}` retains
its base when it reads `p`, so the object is never unique and is always copied. The JIT has no low IR: RC operations
are emitted while mono IR is lowered to Cranelift IR.

## Decision
1. **Scope.** Perceus is for the JIT. The interpreter stays plain RC (it is the oracle, ADR 0003 amended). Both
   backends must stay free of leaks and double frees.
2. **An RC plan, not a new IR.** A pass over each instance of the mono program computes an `RcPlan`: for each read of a
   local, `Dup` (retain) or `Move` (its last use: no retain, and the slot's words are set to 0 after the read, so the
   release when the function leaves does nothing); for each parameter, borrowed or owned; for each reuse site, that it
   reuses. The lowering follows the plan. Liveness is computed backwards over the structured body; a loop is iterated
   to a fixpoint; a local read inside a loop that it was defined outside of is a `Dup` unless the loop assigns the local
   before its next read. A captured local and a `state` slot are never moved.
3. **Borrowed parameters.** A parameter is borrowed when the function only reads it: every use is a `Dup`-free read
   (field or item access, comparison, `match` scrutinee, index, an argument to a native that borrows, or an argument to
   a borrowed parameter of a callee), never returned, stored, captured, or passed to an owned position. The inference
   runs per strongly connected component of instances (as the keys do, `keys.rs`) to a fixpoint, so the decision for an
   instance depends only on its own body and its callees: it is part of what the instance key hashes, and cached code
   stays consistent. A caller passes an argument to a borrowed parameter without a retain and releases a temporary after
   the call. Closure entries and shims keep the owned convention (natives and `RtCtx::call` call them).
4. **Tail calls and borrowing.** A borrowed argument must outlive the callee. In a tail call whose argument to a
   borrowed parameter is owned by the caller (an owned local or a temporary): inside one component the inference makes
   that parameter owned (fixpoint), so recursion keeps its guaranteed tail calls (ADR 0042). Across components the call
   is emitted as a normal call followed by the releases and a return; its frame is not added to a panic's trace, so the
   trace stays the one of a tail call. Such a call cannot recurse without a closure, and closures are owned.
5. **Reuse.** `{p with ...}` whose base is a `Move` (or a temporary) and whose object is unique at run time is updated
   in place; otherwise it is copied as now. A record or tuple that is unboxed (`UNBOXED_WORDS`) has no object and needs
   nothing. `place = value` and `append` keep their helpers. In a `match` arm, when the scrutinee is a `Move`, its object
   is unique at run time and the arm builds a variant or boxed record of the same size, the scrutinee's object is reused
   for it (the fields it does not keep are released first).
6. **Counters.** kachel-rt counts allocations (`allocations()`) and keeps a global count of live objects across threads
   (`live_objects_total()`), next to the per-thread `live_objects()`. With `KACHEL_LEAK_CHECK=1`, `kachel` checks at
   exit that no object is left alive (after the run's tables and globals are released) and otherwise exits with an
   internal error naming the count. The golden harness sets it for every case on both backends.
7. **`kachel dump --stage=low`.** Prints each compiled instance after the plan: its parameters marked `borrowed` or
   `owned`, the body with `dup x` / `move x` at reads, `drop` of the owned slots at exits, `reuse` at reuse sites and
   `tail` on tail calls; `--json` gives the same as data. Goldens cover RC insertion, a borrowed parameter, a reused
   allocation and a tail call.

## Consequences
- New module `kachel-jit/src/rc.rs` (the plan and the inference); the lowering reads it at locals, calls, parameters,
  `RecordUpdate` and `match`.
- A borrowed parameter changes the calling convention of an instance, so the borrow signature is part of its key.
- Found leaks or double frees are fixed with a test each.

## 67-B (implemented)
- **Reads.** The plan (`rc::RcPlan`) is keyed by the address of each `Local` expression in the body it was computed
  from. The body is borrowed for the whole compilation, so the lowering looks up the node it compiles. A read the plan
  does not know is a `Dup`.
- **Owned slots.** The parameters and the slots of `let`s. Captured slots and pattern bindings are never moved.
- **Liveness.** Backward, in evaluation order (left to right). `while` and `for` iterate to a fixpoint; `break` and
  `continue` go to the loop's exit and header; `if`, `match` and `&&`/`||` join their paths; `return` leaves nothing
  live. Kinds the walk does not model (`Element`, `Children`) keep every slot live.
- **`RecordUpdate`.** A base that is a local no field assigns is read after the fields (`rc::fields_first`), so it is
  its last use. The lowering evaluates the fields first in that case only. Otherwise the base is read first, as before.
- **In place.** A boxed base that is a move or a temporary is updated when `kachel_rt::is_unique` says so at run time;
  otherwise the record is copied. Test (c) of `alloc_tests` allocates nothing for 1000 updates (the difference between
  the run with 1000 updates and the run with none is 0; it was 1000 before).
- **`kachel dump --stage=low`.** Every instance of the mono program, as `--stage=mono` lists them. Annotations: `dup sN`
  / `move sN` at reads of locals, `reuse` at a record update whose base is reused, `tail` at a tail call. The parameters
  are listed as `owned`; the owned slots are listed as released at exit.
- **Deviations and limits.**
  - The interpreter is unchanged (it is the oracle).
  - `reuse` is a static mark: the in-place update is decided at run time.
  - The dump marks reads of uncounted values too (`int`), where a move has no effect. The array argument of an
    in-place `xs = append(xs, v)` is shown as a read, though the lowering does not read it (it is used in place).
  - The `dump` lists the instances of the mono program, not the subset the JIT compiles (the same as `--stage=mono`).

## 67-C (implemented)
- **Borrowed reads (point 1).** `rc::Read::Borrow`: a local that its consumer only looks at is read without a retain, and
  the consumer does not release it. Consumers: the base of a field, tuple item or index; both operands of a comparison
  (numeric, string, structural); the arguments of a native and of a built-in that runs on words; the arguments of a call
  to a borrowed parameter; a local match scrutinee. The lowering asks `borrowed` (lower.rs) for these operands; an operand
  the plan does not borrow is evaluated as an owned value and released by the consumer. A borrowed slot stays live
  through its whole consumer; a borrowed operand duplicates when a sibling operand assigns its slot. A match scrutinee is
  borrowed when no arm or guard assigns its slot, and the arms keep the slot live, so an arm that reads it duplicates.
- **Parameter inference (point 2).** `rc::borrow_signatures` works per strongly connected component of the call graph
  (`keys::strongly_connected_components`), callees first. Each component starts with all counted parameters borrowed.
  A parameter becomes owned when a read of it is not a borrow, or the body assigns it, or a tail call of a member of
  the component passes it a value the frame owns. The owned flags only grow. Uncounted parameters are never borrowed;
  in the dump they are listed as `owned`. Closure entries (`<lambda>`, `<closure>`) own all their parameters (their
  callers are closures; the name is how they are told apart in the IR).
- **Calling convention (point 4).** A borrowed parameter is not owned by the callee (`bind_params` per parameter). A
  direct call passes a borrowed argument without a reference; a temporary is released after the call, before the panic
  check. The shim of an entry (Rust calls, component instances) retains only the arguments the callee owns. An item
  wrapper (a function item used as a value) releases the arguments its item borrows, so it makes an ordinary call when the
  item borrows one (a deviation: a chain of calls through such a value does not stay a tail call). `CachedFn` records the
  borrow flags; a debug assertion checks them against the table when cached code is called. The borrow table derives
  from the bodies and the callees, as the instance keys do, so the keys stay valid.
- **Tail calls (point 3).** A tail call passes a borrowed parameter a value the frame owns (an owned local, a temporary,
  a captured value) only when the component makes that parameter owned; within a component this is the fixpoint. Across
  components the call is an ordinary call, then the releases, then the return of the callee's value; its depth is not
  counted (as the interpreter's replaced frame) and the caller's frame is not added to a panic's trace (golden
  `run/tail_borrow_trace`, both backends). A passed-on borrowed parameter stays a jump.
- **Dump.** `params: s0 borrowed, s1 owned`; `borrow sN`; `tail call` for a tail call that is an ordinary call. The JSON
  of `dump --stage=low` has a `borrowed` list.
- **Tests.** rc.rs unit tests for the plan and the inference; `alloc_tests`: a loop of comparisons, a loop of calls of a
  borrowing function, a loop that reads an element and calls a borrowing helper, all with no reference added (`retains()`,
  new in kachel-rt); a borrowing function used as a value (leak check); goldens `run/tail_borrow_chain`,
  `run/tail_borrow_trace`, `dump/low_borrow`, `dump/low_owned_param`, `dump/low_tail_owned`, `dump/low_tail_call`;
  `tail_calls_large::mutual_tail_recursion_with_an_owned_argument_of_depth_ten_million`. The re-blessed goldens are
  `dump/low_json` (the new `borrowed` field) and the comparison dumps (`dup` became `borrow`).
- **Numbers.** `a_loop_of_calls_to_a_borrowing_function_adds_no_reference` (1 000 calls of `same(x, y)` on two string
  locals): before, 2 000 references added; after, 0. Comparison loop (1 000 iterations of `a == b`): before 2 000; after 0.
  The loop of 1 000 `{p with x}` updates allocates 0 objects (as 67-B).
- **Mutation check.** Disabling the in-component constraint (`rc.rs`, `borrow_signatures`) fails the rc unit test
  `a_tail_call_in_a_component_with_an_owned_argument_makes_the_callee_parameter_owned` and the golden
  `dump/low_tail_owned`. It does not change any result: the lowering's fallback call keeps the program correct, so only
  the guaranteed tail property is lost. That loss is not observable at run time with a 512 MiB program stack (the
  fallback adds one frame per two steps, and a depth of ten million did not overflow), so the unit test and the dump
  golden are the only detectors.
- **Open.** Service arguments (`service_call`) are borrowed in the plan but the lowering still retains them, then releases
  them: one extra reference per argument, no leak. Converting `service_call` removes it. Interpreter-call arguments,
  closure calls, `print`, conversions, and `assert` arguments are owned (no borrowing).

## 67-D (implemented)
- **Item wrappers (point 1).** A function item used as a value whose instance borrows a parameter is called through an
  owned variant of the instance (`lower::owned_variant`): the same body with every parameter owned, compiled once per
  unit and not cached. Its own recursive calls go to the variant (`FnCompiler::variant`, `sig_view`); the wrapper
  tail-calls it, so recursion through the value keeps its tail calls. Limit: a mutual cycle that goes through the value
  and passes the variant's (now owned) parameter on to a borrowing callee makes an ordinary call there (the fallback of
  67-C), so that cycle is not a guaranteed tail call. Tests: release `recursion_through_a_borrowing_function_value_of_
  depth_sixty_million_on_the_jit` (it overflowed the stack before the change; depth ten million fits either way, so the
  ten-million test is kept as the acceptance test and cannot tell the two apart), golden `run/tail_item_borrow`.
- **Closure entries (point 2).** `Function` has no structural marker for lambdas and synthetic closures (`captures`
  is empty for a lambda without captures), so `is_closure_function` keeps the name test (`<lambda>`, `<closure>`).
- **Reuse arms (point 3).** `rc::RcPlan` decides a reuse arm: an arm of a `match` on a local that no arm reads or
  assigns and that is dead after the match, whose value (directly or as the last expression of its block) is a
  variant, record or tuple literal that the lowering's shape check accepts (`lower::reuse_fits`: same kind and same
  number of object words; the pattern's tag gives the scrutinee's words). The scrutinee is then read as a move (or a
  duplicate of a borrowed parameter), and the parameter inference counts it as an owning position. Lowering: at the
  arm, after the guard, `kachel_rt::drop_reuse` releases the object's fields when it is unique and returns it as a
  token, else releases one reference and returns 0; the constructor builds in the token (`variant_new_at`,
  `boxed_new_at`; 0 allocates as before). The token is a `Pending::Token` until the constructor takes it, so a return,
  a panic, a loop exit or an arm whose value is not the constructor frees it (`free_token`).
- **Bindings of reuse arms are owned.** `store_slot` already makes a pattern binding a frame-owned reference (released at
  exit), so the plan marks the bindings of a reuse arm as owned: they can move into the constructor or the recursive
  call. Without this, `Cons(h + 1, inc(t))` duplicates `t`, the cell is shared at the next level, and every cell is
  allocated. Other arms keep their bindings as duplicates (67-B).
- **Dump.** `drop_reuse sN` at the `match`, `reuse` at the constructor. Goldens: `dump/low_match_reuse`,
  `run/match_reuse`, `run/match_reuse_exits` (a reuse arm that returns early, and a shared scrutinee), `run/
  tail_item_borrow`. SPEC 11.3 describes the `low` annotations (`LANGUAGE.md` documents no `dump` stage).
- **Numbers.** `mapping_a_unique_list_of_ten_thousand_cells_allocates_nothing`: the recursive map of a unique list of
  10 000 cells allocates 0 (with the bindings still duplicated, measured during the work: 10 000). `mapping_a_shared_list_allocates_each_cell_and_keeps_the_alias`: a shared
  list allocates 10 001 (a cell per element and the `Nil` at the end, which is an object because the enum has payloads),
  and the alias keeps its old values.
- **Mutation check.** `drop_reuse` made to always release and return 0: `mapping_a_unique_list_...` fails (10 001
  allocations instead of 0). Restored.
- **Open.** The interpreter is unchanged. Reuse happens only for a constructor that is the arm's value. A `Nil` of an enum
  with payloads is an object: a unique list reuses it at the end, a shared one allocates it.
