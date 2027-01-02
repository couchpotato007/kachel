# 0082: A menu starts its programs through niri

Date: 2026-12-23 · Status: accepted (proposed by Claude, accepted by the user 2026-12-24). Part of M7 (#181, M7-16).

## Context
The XP start menu (`examples/xp/menu.kl`) starts a program when an entry is clicked. `std/proc.spawn` starts a child of
the shell, and the child is killed with the shell (SPEC 9.3, ADR 0026). A program started from a shell menu must outlive
the shell, and the compositor is the process that owns the user's session.

## Decision
1. **`niri.spawn(command: [string])`** is a public action of `kachel/niri`, next to `focus_window` and
   `focus_workspace`. It sends niri's IPC request `Action::Spawn { command }`, so niri starts the program as its own
   child.
2. **An empty argv panics** with E0512, as an empty argv of `proc.lines` does. The message names `niri.spawn`.
3. **A refused action** is W0005 as for the others. The fake niri records the request as one JSON line,
   `{"Spawn":{"command":["foot"]}}`, and applies nothing else.
4. **`std/proc` is not changed.** Its `spawn` stays a child of the program, for jobs the program owns.

## Consequences
- A program started by the menu is not killed when the shell restarts or reloads.
- The shell needs a running niri to start anything. Without a socket the action does nothing and warns as for other
  actions (W0002, W0005).
- The argv is handed to niri unchanged: no shell is involved, so `["sh", "-c", ...]` is needed for a shell command.
