# 0053: Hot reload on the JIT (M3-21, #71)

Date: 2026-12-20 · Status: proposed (decided by Claude, for review)

## Context
ADR 0034 (amended) and ADR 0035 point 10 ask for: state handed to the next generation by value, closures and regexes
included; compiled code reference counted per compilation unit, alive while closures, subscriptions or state point to
it; the instance cache (ADR 0044, Part B) kept across reloads, so only instances with a new key are compiled; the fake
clock and the fakes of services running on across generations; a reload of one file of the sample bar in under 100 ms.

Facts that shape the decision:
- A JIT closure object holds its code address (word 2) and the stable closure word of its instance key (word 3). An
  interpreter closure holds a `FnId` of its `Program`, which means another function in the next program.
- `Ty::Enum` carries the global id of its declaration; a reload can give that id to another enum, or change the
  variants of the same one, while the printed type (`Mode`) stays the same.
- Compiled code reads the globals at the words it was compiled with (`JitCache::globals`); the cache drops its code
  when the layout of the globals changes. Code that calls a dynamic function (ADR 0050) runs it on the interpreter
  with the `Program` of its session.
- `Compiled::run` and the session run program code on a scoped thread with a large stack, so a heap object can be
  released on another thread than the one that made it.

## Decision
1. **Fakes go on.** The driver builds the fakes once per run. When a generation ends by a reload, its runtime hands
   back its fake clock, with the virtual time it reached as the new start, and its fake niri service with its state,
   its pending scripted events and its log. The next generation starts with them. A real clock and a real niri are
   unaffected.
2. **Reload time.** `reload.status` gains `"ms"`: the wall time of the last successful reload, from the moment the
   debounce fired to the end of the new `main` (check, lowering, monomorphization, compilation, start). `null` before
   the first reload.
3. **State by value.** `CarriedState` holds the `Owned` value and a type fingerprint instead of JSON. The fingerprint
   is the printed type plus the definitions (name, variant names, payload types, recursively) of every enum the type
   reaches. A state is kept when its path, component, name and fingerprint are equal; its words are then rewrapped
   with the new state's `TypeInfo` (the layouts are equal because the structure is). Otherwise it is initialised
   anew. A type that reaches `Element` or `Signal` is never carried.
4. **Closures on the interpreter** are not carried: a state whose value reaches an interpreter closure is initialised
   anew (the oracle has no compiled code to keep, and its `FnId`s belong to the old program). Regexes and every other
   value are carried on both backends.
5. **One cache per run.** The JIT driver keeps one `JitCache` across generations; a reload compiles with it, so an
   instance whose key is cached is not compiled again. Before a compilation the cache drops the entries whose keys
   the new program does not have.
6. **Code units.** The module of one compilation is a code unit, held by `Arc` (`CodeUnit`). A unit holds the units
   whose cached code its code calls; a cache entry holds the unit of its code; a `Compiled` holds its own unit and
   the units of the cached code it calls. The cache keeps a `Weak` of each unit it made, for `JitCache::live_units()`.
7. **Carried closures keep their code.** kachel-rt gets a pin registry: `closure_pin(p, token)` ties a token
   (`Box<dyn Any + Send>`) to a closure object; when the object is released, its tokens are dropped. The registry is
   global (a mutex, with an atomic flag so a release with no pins costs one load), because objects can be released on
   another thread. At a reload every JIT closure reached from a carried state is pinned to the unit of its code
   address. A closure whose key the new program compiles to the same code needs no pin, but pinning it is harmless.
8. **When a closure cannot be carried.** A JIT closure is carried only if its unit was compiled with the globals
   layout of the new generation and its unit has no interpreter call site (ADR 0050). Otherwise the state that holds it
   is initialised anew, as for a type change.
9. **Subscriptions** end with the old runtime (ADR 0034 decision 4), so they hold no code across a reload.

## Consequences
- `kachel-rt` gains `closure_pin` and a release hook for closures; `kachel-jit` gains `CodeUnit`,
  `JitCache::live_units()` and a `compile_session_with(mono, &mut cache)`; `kachel-ui` carries `Owned` values;
  `kachel-cli` keeps the fakes and the cache across generations.
- ADR 0034 decision 6 (JSON) and its first deviation (fakes start again) are replaced by this ADR.
- Tests: `crates/kachel-cli/tests/hot_reload.rs` runs on both backends; new cases for a closure and a `Regex` in state,
  an enum whose definition changed, virtual time across a reload, and the reload time of the sample bar (asserted
  under 1000 ms in the default suite; the 100 ms goal is reported, not asserted). A kachel-jit unit test checks that
  an old unit stays alive while a pinned closure lives and is freed when it is released (`live_units`).
- Known limits: a carried closure whose function is gone from the new program has no `FnId` there, so
  `body_span` gives `None` for it and it cannot be used as a component or a `for` key; the in-place reuse of #67 must
  not reuse a pinned closure object without releasing its pins.

## 71-B (implemented)
Deviations from points 3 and 4, for review:
- The fingerprint is computed at run time (`kachel_rt::fingerprint`) from the printed type given by the checker and the
  enums installed for the running generation (`EnumTypes` now carries the enum's name). It is taken when a state is
  handed on (`carry_out`) and when the next generation takes it (`carry_into`), each with the tables of its own
  generation. The checker and the IR are unchanged.
- "Reaches a closure" is decided on the type, not on the value: a state whose type contains a function type (even an
  empty array of one) starts over on both backends. 71-C changes only the JIT side.
- The state is rewrapped with the type information of the cell's current value (the new initializer's value), not
  decoded from JSON; the layouts are asserted equal.
- The inspector shows a value that reaches a closure or a regex as the string `<type>`: the JSON encoder stopped the
  shell on a regex state, so `tree` and `state.get` now stay safe with such a state.
