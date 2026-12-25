# 0098: `shell.on_change` runs a handler when a value changes

Date: 2026-12-25 · Status: proposed (decided by Claude, for review)

## Context
A binding shows a changed value, but nothing could *act* on a change: bindings and `derived` values must not write a state or call an
action (E0510), and only `shell.each_output` called the program back, for outputs. The monitor editor of `examples/bar` needs it twice (a
monitor is plugged in or out while a change waits for a confirmation; a known set of monitors gets its profile), and the border colors of
niri follow the theme. Polling with `time.after` would wake an idle shell.

## Decision
`shell.on_change(read: fn() -> a, f: fn(a) -> ())` is an action. `read` is a binding of the program: it is computed at the call and again when
what it read changed. When its value is not equal to the last one, `f` runs with the new value.

- `f` is a handler. It is queued and runs in the next turn of the loop, after all bindings are up to date, so it sees no half-changed state
  and may write what `read` reads. An `f` that never comes to rest keeps the loop busy, as a timer that restarts itself does.
- When several values change at once, the handlers run in the order of the `on_change` calls.
- The value at the start is no change. A program that needs it calls `f` itself.
- It has no end of its own and belongs to the program, not to the component that calls it, as `shell.each_output`. A reload starts `main`
  again, and with it the calls.
- A panic of `read` at the call is a panic of the call; later it is reported like the panic of a handler. A panic in `f` changes nothing (ADR
  0009). In a binding or `derived` value the call is E0510.

## Alternatives
- An effect in a component, as in other reactive libraries: it invites to compute state from state, for which there is `derived`. No example
  needed it.
- A callback in each service (`niri.on_monitors`): one per source, and none for a `state` or a `derived` value.
- Syntax (`on x do … end`): the language stays minimal.
