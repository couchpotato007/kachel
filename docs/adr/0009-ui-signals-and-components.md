# 0009: Fine-grained signals, components, and no effect system

Date: 2026-12-19 · Status: accepted (decided by the user)

## Context
Options were fine-grained signals (SolidJS), the Elm architecture (one model, `update`, `view`, rebuilt and diffed
on every change) and immediate mode (redraw everything every frame). The shell must idle at 0 % CPU and update only
what changed, like Noctalia's retained scene graph.

## Decision
1. Fine-grained signals: `state`, `derived`, bindings; glitch-free, topological, batched per frame. Dependencies
   are tracked at runtime first; static resolution is a later optimization with the same semantics.
2. Components are declared with `component`; they own a scope; `state` is only allowed in them. Props are a record
   pattern with defaults (`component Clock({format = "%H:%M", size})`).
3. Elements are `Name { prop = v, child, ... }` with `if`, `for ... key` and `match` as children.
4. **No effect system** in the types. A binding that writes `state` or calls an action panics with a clear
   diagnostic (`E0510`).
5. A panic in an event handler aborts the handler, discards its state writes and is reported; the shell keeps
   running. A component that panics while it is built is replaced by an error placeholder.

## Consequences
- Simple types; purity of bindings is checked when they run, not when they compile.
- The inspector can show each property's dependencies.
