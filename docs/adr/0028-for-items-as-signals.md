# 0028: Items of a `for` are signals

Date: 2026-12-19 · Status: accepted (proposed by Claude, accepted by the user 2026-12-19)

## Context
ADR 0024 keeps an item of a `for` by its key. When the key is kept but the value changed, the item was rebuilt, because
its bindings had captured the old value of the pattern name. M2 ticket #26 needs a `for` over a service's workspaces, where
one workspace changes its focus while the others stay as they are: the changed item should update, and the others should
not run again.

## Decision
1. A `for` whose pattern is a name binds that name to the item's **signal**: the body closure gets a cell holding the item,
   and reads of the name are reads of the cell (like a `state`). A binding that reads the name is then updated when the
   item changes.
2. A reconciliation (ADR 0024, rule 5) keeps an item whose key is kept: when its value changed, its cell is written with
   the new value, and no instance is built again. A new key is built, a key that is gone is destroyed, as before.
3. A `for` whose pattern destructures (a tuple or a record pattern) keeps the old rule: the body gets the plain item, and a
   changed item is rebuilt. Its names are fixed when the item is built.
4. The key closure still gets the plain item, so keys are computed as before.

## Consequences
- ADR 0024's deviation about changed `for` items is removed.
- An item with a changed value runs its own bindings again, and the other items' bindings do not run (a unit test in
  `kachel-ui` counts the `print` calls of a binding).
- A `for` item's cell is owned by its group, and is released with it.

## Amendment (2026-12-19, decided by the user)
Point 3 is replaced: a `for` whose pattern destructures binds each name of the pattern to a derived value of the item's
cell, so a changed item updates its bindings and keeps its instances and their state, as with a plain name. The two
forms behave alike; an agent cannot tell them apart by their cost. Ticket under #34, after the JIT runs components.
