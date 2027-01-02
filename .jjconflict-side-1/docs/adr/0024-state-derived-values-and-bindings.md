# 0024: State, derived values, bindings and the reactive tree

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-19)

## Context
M2 ticket #21 makes a shell reactive (SPEC 10.2): a component keeps `state`, shows `derived` values, and its props and
regions follow them. ADR 0022 and ADR 0023 fixed the element tree, built once. This ADR records how the tree is kept up
to date, the rules a program must follow, and the JSON that `kachel render` shows and sets. The signal core is in
`kachel-ir` (`signal.rs`); the tree that uses it is `kachel-ui` (`tree.rs`).

## Decision
1. **Declarations.** `state x = e` and `derived x = e` are statements of a component body, directly in it (E0325
   otherwise). A top-level `state` is a parse error. A `state` is a cell; a `derived` value is a memo, read-only.
   Amended by ADR 0090: a top-level `state` and `derived` are package state, not parse errors.
2. **Writes.** A lambda in the body may write a `state` of its component (`count = count + 1`, for example an
   `on_click`). The body itself may not (E0326), and a `derived` value cannot be written (E0203). A lambda that writes a
   state while a binding or a derived value is computed fails at run time with E0510: the write would change the value
   being read.
3. **Signals.** Cells and memos form one graph. A read records a dependency; a write marks the readers dirty. A memo is
   checked on read by its dependencies' versions, so each value is computed at most once per change, and an equal
   result stops the propagation (equality cut-off). `flush` returns the signals that changed, in height order.
4. **Bindings.** Each element prop is a binding (a thunk made from its expression). The tree keeps the binding and reads
   it when the tree is shown. A component instance gets one cell per prop; a parent's binding writes that cell when it
   changes, so a child's props follow the parent's state.
5. **Regions.** `if` and `match` are one selector binding that gives `(index, value)`; a change rebuilds the branch when
   the index or the value changes. `for` is one items binding; the children are kept by key. An item whose key and value
   are unchanged keeps its instances; a new key is built; a key that is gone is destroyed. A duplicate key is E0508, as
   before. The signals a branch or item makes are released with it.
   A released cell is a tombstone: it keeps its last value, reads return it untracked, writes to it are ignored, and it
   is not live. A timer or a prop binding may still reach it. A released `derived` value is a tombstone too (#272): it
   keeps its last value and is not computed again. Before, a timer that read it after its component was gone aborted.
6. **Failures.** A failing binding replaces the component that owns it by an error node (ADR 0023). Its cells stay
   until the component is destroyed; its bindings, memos and regions are released with its tree (ADR 0023).
7. **JSON schema of a state.** A `state` whose type has no variable and satisfies `serde` has the JSON shape of its
   type (the mapping of ADR 0020). `kachel render --state PATH.NAME=JSON` decodes the value with it (E0006), sets the
   state of the instance at PATH (E0007 when there is none, the root being named by its component), and then the tree
   settles. The name must be a `state` (E0008).
8. **Scene.** A component node has `path` (`Counter`, `Counter/Badge[0]`, or `Counter/Badge[key]` for a `for` item), and
   its `state` and `derived` values. Every element node has `bindings`: for each bound prop, the names of the signals it
   reads now (for example `state Counter.count`).

## Deviations
- A `match` branch is rebuilt when the scrutinee's value changes, even if the arm is the same.
- The keys of a `for` are computed without tracking, when the items change.
- E0508 is raised by the UI, so its stack has only the key closure frame.
- E0510 names the origin of the binding in its text (line and column), since the stack shows closure frames only.
- Prop bindings run in closure frames, so the stderr stacks of existing panics show `<closure>` lines.

## Consequences
- A program's state changes only through lambdas, which keeps the bindings pure and the tree's update order simple.
- Goldens of the existing render cases change in two ways: the scene has a `bindings` key on each node, and some panic
  stacks show closure frames. The PNGs do not change.
- `--state` is a test and inspection tool: an agent can set a state, render, and read the scene without an event loop.
- Dependency tracking is per read, so a memo reads only what its body reads on that run.
