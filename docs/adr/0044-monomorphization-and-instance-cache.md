# 0044: Monomorphization, the mono IR and the instance cache (M3-12)

Date: 2026-12-20 · Status: accepted (proposed by Claude, accepted by the user 2026-12-20)

## Context
ADR 0035 decides that every polymorphic function is monomorphized before it is compiled, and that a compiled instance
is cached by a key of its body, its type arguments and its callees. Issue #62 (M3-12) carries this out, together with
closures and function values. The ticket is split in two parts, done one after the other: Part A (this ADR, first
section) makes the mono IR and compiles it; Part B (closures and the cache) gets its own section later.

## Part A decisions

1. **Instances.** An instance is a function item or a lambda of the program with a substitution σ of its type variables.
   The variables of a function are those of its type and of its body, lambdas included (ascending id order). The checker
   puts every body variable in the type of its function, so for a function item this is the variables of its type. An
   instance is keyed by the function and its type arguments (σ in that order); two calls with the same key share one
   instance. A variable that no match binds is `unit`, as in the interpreter (`kachel_rt::subst::close`).
2. **Calls.** A call of a function item gets the instance of the callee's type matched one-way against the concrete
   callee type at the call site (`kachel_rt::subst::matches`, the same match as the interpreter's `callee_subst_in`).
   A function used as a value is an instance the same way (Part B gives it a closure).
3. **Lambdas.** A lambda is an instance of its function with the σ of the instance that creates it. The creating
   instance refers to it with `LambdaInstance { instance, captures }`.
4. **The mono IR is the typed IR.** The mono program is `MonoProgram { instances, global_count, inits, entries,
   components, sources }`. An instance has the function's name, file, parameters, slots and captures, and a body
   whose every expression type is concrete. The IR is the same `Expr` type, with two variants that exist only in mono
   bodies: `Instance(index)` replaces `Function`, `LambdaInstance` replaces `Lambda`. The interpreter never sees them
   (its match arms are unreachable).
5. **Roots.** The initializers that run (sources are not initializers, ADR 0027), the components, and the entries given
   to `monomorphize`. Nothing else is instantiated: an unused generic function has no instance.
6. **Constraints need no dictionaries.** After substitution every operator and native call has concrete types. The JIT
   emits the operation of the concrete type (int or float arithmetic, a native with the `TypeInfo` of the concrete type).
7. **Names.** `name[t1, t2]` in the variable order, or `name` without type variables. The types are printed as the
   checker prints them. Frames of panics and the CLIF dump keep the source name (`Function::name`).
8. **The JIT compiles the mono program only.** `kachel_jit::Compiled::compile(&MonoProgram)` and
   `run_entry(&MonoProgram, entry, out)`; `Compiled::run(entry)` still takes the function of the entry. Cranelift names
   are `kachel_{instance}_{name}`. The "polymorphic function" E0017 is gone: a generic function is compiled at each
   type it is used at.
9. **`kachel dump --stage=mono`.** Text: `; instance NAME` and the body, one expression per line, indented, each
   `head : type`; a blank line between instances. JSON: `{"stage": "mono", "instances": [{"name", "type_args", "body"}]}`
   with the body as one string of lines. Roots are `main` and the initializers. `--function NAME` keeps the instances of
   that function. E0019 lists `clif, mono`; `low` is still not available.
10. **Polymorphic recursion (Claude).** A call whose type arguments nest deeper than 32 levels makes infinitely many
    instances (`fn wrap(n: int, x: a)` calls `wrap(n - 1, (x, n))`). Monomorphization stops there and marks the program
    `refused` with the call's location. The JIT reports it as E0017 "the polymorphic recursion of `NAME`"; the
    interpreter, which only ever sees the depth of the run, still runs it (`run/polymorphic_recursion_annotated` stays in
    `jit_unsupported.txt`). Compiling such a program would need a boxed fallback, which is not planned for M3.
11. **The list.** `run/export_polymorphic`, `run/polymorphic_id` and `run/std_math` pass on the JIT and left
    `jit_unsupported.txt` (104 → 101 case lines). The other M1-04 and M1-08 cases in the list are blocked by tuples,
    records, enums, arrays, lambdas and function values, which are later tickets or Part B.

## Known gaps after Part A
- `ElementKind::Component` keeps its `FnId`: shell programs are refused by the JIT before this matters (M3-24 widens the
  JIT to shells, and the element reference then needs an instance).
- `json.decode` and `state` keep the schema and type text of the generic function. Their instances in generic
  functions are not recomputed. The JIT refuses both until its later tickets.

## Part B: closures, function values and the instance cache

Part B covers the same status as the whole ADR: accepted (proposed by Claude, accepted by the user 2026-12-20). The decisions of the ticket are
kept as written unless a point below says "Deviation".

12. **Closure objects.** A lambda value, a function item used as a value and a built-in used as a value are closure
    objects of the ADR 0036 layout: header, the closure entry in the code word (`CLOSURE_CODE`), the instance word, the
    environment from word `CLOSURE_ENV`. A lambda captures by value: each captured word is copied and retained when the
    closure is made. A function item has an empty environment. A built-in used as a value gets one wrapper per concrete
    type it is used at.
13. **Entry and adapter.** The closure entry is a tail-convention function `(ctx, closure, params...) -> result` that
    reads its environment from the object. The instance word holds the address of an *adapter*, a SystemV function
    `(ctx, closure, args, ret) -> u32` that retains the closure and its counted arguments, calls the entry, stores the
    result word and returns the context's panic flag.
    *Deviation:* the decided design stored an index into a per-compilation instance table. The table would need an owner
    shared with the cache, and the adapter address is what the callback needs, so the table is not built.
    The `RtCtx::call` hook (`kachel_jit_call_hook`) runs a closure through its adapter, so natives such as `sort_by` call
    Kachel closures. A panic in the callback stays the run's pending panic with its own stack; the call site of the native
    adds its frame (`kachel_jit_native_panic`).
14. **Calls through function values.** `call_indirect` on the code word, and `return_call_indirect` in tail position
    (ADR 0042): 100 000 closure tail calls run in constant stack. *Deviation:* adapters do not count depth (E0506); the
    depth check stays at the calling site, as for direct calls. Intrinsics are called with an ordinary call, in the
    item wrappers too, as the interpreter does.
15. **Ownership and leaks.** Closure objects are reference-counted (ADR 0043). Parameters are owned by the callee. A
    closure held by a global is released when the run ends. The leak tests with closures cover a closure that captures
    strings and is called in a loop, a closure that panics in a frame holding closures and strings, and a closure held
    by a global. A mutation check removed the retain of a captured value and, separately, the release of the closure
    object: each made the leak tests fail.
16. **Instance keys.** Each instance has a 64-bit key (`std::hash::DefaultHasher`, deterministic in one build): the hash of
    its function (name, file, parameters, types, body with spans, captures) and its type arguments, and the keys of the
    instances it refers to. Mutually recursive instances (a strongly connected component of the reference graph, Tarjan)
    hash all their members together, and each member's key is that hash with its position. The code is `keys.rs`.
    *Limit (fixed in Part C, point 25):* the body text contained instance indices, so a change that added instances
    renumbered the later ones and missed the cache for their callers.
17. **The cache.** `JitCache` keeps, per key, the address of the compiled code, its Cranelift signature and the modules
    that own the code. A compilation declares and compiles only the instances whose key is missing. A call of a cached
    instance goes by its absolute address: `iconst` and `call_indirect`, or `return_call_indirect` in tail position.
    *Deviation:* the decided design named `JITBuilder::symbol_lookup_fn` and `kinst_<key>` names. The address is known
    when the callee is compiled, so no symbol resolution is needed.
    The panic-site, frame, closure, type-argument and literal tables are one append-only table shared by the cache and
    all compilations, because cached code refers to their indices. The table owns the string literals, which are released
    when the last compilation drops it. Lambdas are not cached: they are compiled with the function that creates them.
    The roots (initializers and entries) are cached like any function; only their shims are made per compilation.
18. **Counting.** `Compiled::compiled_instances()` counts the functions and lambdas that a compilation compiled. Shims are
    not counted. The tests (`kachel-jit`, `cache` tests) check: an unchanged program compiles 0 instances after 4 on the
    first compile; changing `helper` compiles `helper`, its caller `mid` and the root `main` (3), not the unrelated `other`;
    changing only `main` compiles 1 and calls the cached callees by address.
19. **Not wired into the CLI.** `kachel run` compiles once, so the CLI keeps no cache yet. Hot reload (M3-21) keeps one
    `JitCache` across reloads. `dump_clif` compiles with an empty cache.
20. *(Superseded by Part C, point 23.)* **Let-polymorphic lambdas are refused.** `let pair_id = fn(x) x end`, read at `int` and at `string`: the checker closes
    the lambda's type, so the instance made from it has `unit` parameters, and the first read at another type crashed
    the JIT. Monomorphization now finds a `let`-bound lambda whose slot is read at another type than the lambda's, and
    refuses the program (`RefusalKind::PolymorphicLocal`, E0017 "a local function of a polymorphic type"). The
    interpreter runs it. Running it on the JIT needs an instance per use (a closure of the lambda made at each use with
    that use's substitution), or the checker keeping the type variable on the lambda; neither is done. `run/local_polymorphism`
    stays in `jit_unsupported.txt`.
21. **Interpolated units.** `"{()}"` shows as `()` on the JIT, as on the interpreter. The JIT used to hit an `unreachable!`
    here. `run/string_escapes` passes.
22. **The list.** `jit_unsupported.txt` went from 101 to 92 case lines: `run/closure_capture`, `run/higher_order`,
    `run/lambda_local_var`, `run/lambda_panic`, `run/pipe_parenthesised_call`, `run/tail_closure_deep`,
    `run/builtin_value_words`, `run/num_default` and `run/string_escapes` pass on the JIT. The rest are blocked by records,
    arrays, tuples, enums, `Option`, maps, standard library natives, `for` loops and shell components, and by point 20.

## Known gaps after Part B
- A closure's function word was the program's function id (`FnId`), which a cached instance keeps after the program
  renumbers its functions. Fixed in Part C, point 25.
- Let-polymorphic lambdas are refused rather than run (point 20). Fixed in Part C, point 23, except for a captured one.

## Part C: let-polymorphic locals, stable keys, closure words

Part C follows Part B and is decided by Claude, accepted by the user 2026-12-20. Ticket and notes: #62, the decisions note of M3-12.

23. **Let-polymorphic locals are copied per use type.** A `let` whose value is pure (a literal, a function or built-in
    item, a lambda, a read of a local, or a tuple, array, record or variant of those) and has type variables of its own
    (`generalised`: the variables of its value that are not in its function's type) is split in `mono`: one copy per
    concrete type the local is read at (`split_let`). A copy is the value under a substitution that binds the generalised
    variables to that use's type (one-way match, `kachel_rt::subst::matches`), so a lambda copy is an instance at that
    type. A single use keeps the slot; several uses get a fresh slot each (`Function::slots` grows). Every read of the
    local is renamed to the copy of its type. The `let` is split inside a generic function too, per instance.
    `run/local_polymorphism` passes on the JIT and left `jit_unsupported.txt`.
    *Consequence:* an instance takes only the variables of its function's type (`vars_of`), not those of its body. The
    variables a `let` generalises are not in that type, so `main` stays `main` (not `main[()]`).
    *Deviation:* a let-polymorphic local that a lambda captures is still refused (`RefusalKind::PolymorphicLocal`, E0017
    "a polymorphic local that a lambda captures"). Its capture is typed in the creator's variables, which the copies do not
    tell apart, and no golden needs it. The interpreter runs it. Removing the refusal means typing the capture at each
    copy's type (the lambda's copies, or the capture's type under the copy's substitution).

24. **Stable keys.** The key of an instance hashes its body with every instance reference (`Instance`, `LambdaInstance`)
    replaced by the referenced instance's key (`relabel_instances`). Inside a strongly connected component the reference
    is the member's position in the canonical order of the component: by function source name, then type arguments printed.
    No index of the mono program is in a key. A new unrelated initializer renumbers every instance; the test
    `a_new_initializer_renumbers_the_instances_and_only_the_new_ones_are_compiled` checks that only the initializer and
    the new function are compiled. *Deviation:* the ticket's extension named "a new unrelated function"; a function that
    no root reaches makes no instance, so the test adds an initializer, which is a root and renumbers everything.

25. **The closure word is the key.** A closure's function word (`ClosureSite::function`) is the instance's key masked to
    40 bits (`keys::closure_word`), so it is below the built-in base of the interpreter's function words (`words.rs`).
    It was the program's `FnId`, which a cached instance keeps when a program renumbers its functions. The instance word
    was already the adapter's address (Part B, point 13), so it does not change. Test:
    `a_closure_names_its_instance_by_the_key_and_keeps_the_name_when_instances_renumber`.
    *Deviation:* the mask. A full 64-bit key could be read as a built-in by the interpreter's `named_of`, which the JIT's
    closures never reach; 40 bits keep the word clear of that range without a second table.

26. **The list.** `jit_unsupported.txt` went from 92 to 91 case lines (`run/local_polymorphism`).

27. **Checks.** The cache tests of Part B (an unchanged program compiles 0; `helper` recompiles 3; the entry calls cached
    callees by address) pass unchanged, as do the goldens: no expected output moved.
