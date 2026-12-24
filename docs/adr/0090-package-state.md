# 0090: `state` and `derived` at the top level of a package

Date: 2026-12-24 · Status: accepted (decided by the user in the M10 grilling session). The points under "Details" were
proposed by Claude and accepted by the user on 2026-12-24. Amends ADR 0024 (point 1: a top-level `state` is a parse error).

## Context
A program has no changeable value that all components can read: `state` lives in a component and is handed down as props. A theme
needs such a value, and so do a launcher, notifications and settings later. Only the sources of built-in services were global.

## Decision
1. `state x = e` and `derived x = e` are allowed at the top level, with the visibility of any item (`pub`, package, `local`).
2. Everyone who sees the name may read it; the read is tracked like that of a component's `state`.
3. Only the package that declares a `state` may write it. Other packages call its functions.
4. It keeps its value across a hot reload, like the `state` of a component.

```lua
pub state dark = true
pub derived colors = if dark then scheme.dark else scheme.light end
pub fn toggle() dark = not dark end
```

## Details (proposed by Claude, accepted by the user)
- The first value is computed with the top-level `let`s, in the order of their dependencies; a cycle is E0204.
- A write from another package is a check error with its own code. A write while a binding or `derived` value is computed stays E0510.
- A named function may write package state. The body of a component may not (E0326).
- A top-level `let` that reads package state directly would keep its first value for ever: a check error that suggests `derived`.
- A shader function may not read package state (E0346, as for a component's `state`).
- Its type must be fully known: package state is never polymorphic.
- On a reload a value is kept by package path, name and printed type, by the rules of ADR 0034.
- Package state has the package path as its place in the inspector and in `--state`, and appears in `bindings`. `kachel test` gives
  each test fresh values.

## Alternatives
- A built-in service `kachel/theme`: solves one case only (ADR 0089).
- A context handed down the tree: a second way of passing values, invisible in the props.

## Consequences
- A program can have global state. The rule that only the own package writes keeps the places of change easy to find.

## Built (#216)
- The global holds the handle of a signal; a read is a handle in a slot plus a signal read, so neither backend has a new node.
- A compiled run without a session makes the signal at the first use.
- A write from another package is E0347; a top-level `let` that reads package state is E0348.
- A number that nothing fixes is an `int`.
- `state a = b` copies the first value of `b`.

## Built (#217)
- The place of package state is its package path (`theme`, `ui/parts`), `main` for the root package.
  An instance with the same path comes first.
- A reload takes the values of package state before `main` runs, by path, name and printed type (ADR 0034).
  What is not taken is dropped.
- `state.get`, `state.set`, `--state PATH.NAME=JSON`, `record do=state.set` and the MCP tools use that path.

## Built (#218)
- `kachel query` and the editor name package state `state` or `derived` (kind) with its type; hover shows `state dark: bool`.
- Completion offers `state` and `derived` at the top level and after `pub` and `local`; after `pkg.` only the pub ones.
- Rename and references cover the declaration, the reads, the writes and the interpolations of both packages.
