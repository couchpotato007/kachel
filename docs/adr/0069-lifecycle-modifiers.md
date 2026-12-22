# 0069: Lifecycle modifiers

Date: 2026-12-21 · Status: proposed (decided by Claude, for review). Implements #112 (M5-05), the lifecycle part of the
motion work of M5 (#106). Builds on the transitions of ADR 0067, the animated bindings of ADR 0068, the modifiers of
ADR 0033 and the regions (`if`, `match`, `for`) of ADR 0022 to ADR 0024.

The syntax is amended by ADR 0076 and ADR 0077 (M6).
With blocks (M6-08) a returning node's runs have kind `starting`.

## Context
A transition animates a value that changes on a node that stays. An `if` that shows a panel, or a `for` that removes an
item, builds or drops a node at once, so the node appears or vanishes without a glide. The motion state (ADR 0067, 0068)
keyed its nodes by their path in the tree, so a sibling that an `if` toggled shifted the path, and with it the state, of
every node after it. A keyed `for` reorder had the same effect.

The design keeps the language minimal (ADR 0010): the two modifiers are utilities of `kachel/style`, not syntax.

## Decision

1. **Identities.** A node has an identity (`Node::ident`), stable across the frames of a surface. The root is `0`. A child
   of an element or of an instance has the identity of its parent, `/` and its index among the entries of its parent
   (`0/2`). A node that a region produces has the identity of the region's entry, then the key of its group as shown
   and the index of the child in the group: `0/2[3]0` is the first child of the group with key `3`. The key of an `if` or
   `match` branch is the branch index. Motion keys its state by the identity; hover, press and the inspector paths stay
   positional (`mark`, `node=`).

2. **Starting.** `starting([...])` is a modifier that is folded only in the first frame of a node (`State::starting`).
   The values it gives are the values the node glides from. For each field whose value differs from the normal one and
   that the node's transition group covers, the motion starts a run of kind `starting` from that value to the normal one,
   with the node's duration, easing and delay (the delay holds the starting value). An uncovered field shows the normal
   value at once. Drivers (springs, tweens) do not run on this: a `starting` value is a transition.

3. **Exiting and ghosts.** `exiting([...])` is folded only for a ghost (`State::exiting`). The motion keeps, for each node
   of a frame that has an `exiting` modifier, a copy of its subtree as shown, its parent's identity, the identities of
   its previous siblings and the inherited values it was folded under. When such a node is missing from the next frame and its
   parent is still there, it becomes a ghost:
   - the ghost is a frozen copy of the subtree; its root runs to the `exiting` values of its style, the covered fields on
     its transition (kind `exiting`), the others jump; its descendants are frozen and run nothing;
   - a ghost is put back into the tree before layout, after the nearest previous sibling that is still there, else before
     all children of its parent, so it keeps its place in the layout until its glide is done (until #125 it went to the end
     of the children when the one sibling before it was gone or it was the first child);
   - a ghost whose parent is gone is dropped; a ghost with no field to glide is no ghost at all;
   - a ghost is removed in the frame its last run is done.

4. **Input.** A node with `exiting: true` (a ghost, and its subtree) takes no pointer input: `hit`, `topmost` and so
   `pointed_at` and `pressed_at` skip it. Key routing will skip it too.

5. **Reappearing.** A node that returns with the identity of a ghost drops the ghost. Its fields start runs from the values
   the ghost shows, with the node's own transition (kind `transition`), not from its `starting` values.

6. **Scene.** A ghost carries `"exiting": true` (the key is left out otherwise). A run in `animations` has kind `starting`
   or `exiting` as well as `transition`, `tween` and `spring`.

## Consequences
- A node whose style has an `exiting` modifier is copied into the motion state every frame. The cost is the size of the
  subtrees of such nodes, which the program chooses; a node without the modifier costs nothing extra.
- Only the removed root animates. A descendant of a ghost does not glide on its own; a program that needs a glide for an
  inner part gives the inner part its own `if` with its own `exiting`.
- The ghost takes no pointer input, and it is laid out with the values it showed at the start of its exit.
- Two keyed items with the same key are refused already (E0508), so the identity of a keyed item is unique among its siblings.
  The identity is a string that is compared, never parsed.
- Golden coverage: `enter_if`, `exit_if`, `exit_toggle_quick`, `for_keyed_reorder`, `enter_first_frame` (inspect), and the
  clock of the sample bar (`sample_bar`, date on click).

## Amendment (2026-12-22, #125, decided by Claude, for review)

A ghost, or any sibling that comes or goes, moves the index of the nodes after it. The pointer of a surface keeps index paths,
so each frame moves its hovered and pressed paths to the new tree by the identities of the nodes: a node stays hovered while a
sibling leaves, and a press and a release around the change are one click. A node that is gone is no longer hovered.
