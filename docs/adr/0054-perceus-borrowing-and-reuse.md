# 0054: Borrowed parameters and in-place reuse (Perceus, M3-17, #67)

Date: 2026-12-20 · Status: proposed (decided by Claude, for review)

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
