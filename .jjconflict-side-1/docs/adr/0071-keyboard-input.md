# 0071: Keyboard input, headless

Date: 2026-12-21 · Status: proposed (decided by Claude, for review). Implements #115 (M5-08) of the motion and panels work
(#106). Builds on the element props of SPEC 10.1, the node identities of ADR 0069 and the inspector of ADR 0031.
Extended by ADR 0101 (Tab, `focused`, key repeat).

## Context
A shell cannot react to a key: nothing can be closed with Escape, and a panel cannot move a selection with the arrows.
The shell must be testable without a compositor (ADR 0031), so the key path has to exist headless first. Wayland keyboard
input (M5-09) will feed the same path. Text input (a text field, IME) and Tab traversal are out of scope (M12).

## Decision

1. **The prop and the record.** Every built-in element (`Text`, `Button`, `Row`, `Column`, `Box`) takes `on_key`, a
   function `fn(k) -> bool` (`PropTy::KeyHandler`, optional, SPEC 10.1). The record `k` has the labels `name` (the xkb keysym
   name: `Escape`, `Down`, `a`), `text` (the text the key produces), and the flags `ctrl`, `alt`, `shift` and `super`. The
   handler returns `true` when it handled the key. The record type is structural, with its labels sorted; it has no name.

2. **The label `name`, not `key`.** `key` is a reserved word of the language (the `key` of a keyed `for`), so `k.key` does
   not parse, and the language has no escape for a keyword after `.`. The label is `name` instead (decided by the
   coordinator, after the first implementation stopped on it). The parser does not change. `super` is not a keyword, so
   it is the label of the logo modifier. The inspector's parameter stays `key=`: it is not a language identifier.

3. **Focus is a node identity.** Each surface session keeps `focus`: the identity (ADR 0069) of the focused node, or none
   for the surface root. A click that reaches the surface sets it: the `click` method (at the point, or the `node=` given),
   and a `pointer` `up` over the pressed node. Both use the node at the point (or the given node) and take its nearest
   ancestor-or-self with `on_key`; when there is none, the focus is the surface root. A focus identity that is no longer in
   the tree, or whose node is leaving, counts as none. An identity survives the changes of the tree that move a path (a
   sibling toggled by `if`), which a path would not. The focused node is marked `focused` in the scene (`"focused": true`,
   on that node only).

4. **Bubbling.** A key starts at the focused node and goes up through its ancestors to the surface root. Each node on the
   way that has `on_key` is called with the record, as one transaction (the writes are committed when it returns, and
   rolled back on a panic, ADR 0031). A `true` stops the bubble. With no focus, the key starts at the root element: the
   root node, or below it the first node that is not a component, since a component is a wrapper without an element of its
   own. A panic in a handler is reported as the other handler panics are and stops the bubble. Leaving nodes (ADR 0069)
   are skipped and never called.

5. **The inspector.** The method `key {surface, key, text?, mods?}` delivers a key headless. `key` is required and is any
   non-empty string. `text` defaults to empty. `mods` is a comma list of `ctrl`, `alt`, `shift` and `super`. An unknown
   modifier is E0033 and no key is delivered. The reply is `{"handled_by": PATH | null, "focused": PATH | null}`, as
   `click` replies with paths. The tree is settled and a frame drawn after it, as after `click`. In a `steps` file the
   line `key ARGS` is `inspect key ARGS`.

6. **Out of this decision.** Tab traversal, a text field, IME and the xkb mapping (M12, and M5-09 for the Wayland side). A
   focus is not kept across a hot reload: the surface of the new generation starts with none (not tested yet).

## Consequences
- A bar takes no keyboard focus on its own on niri; keys reach a shell only where the compositor gives it focus. The sample
  bar's Escape demo is tested headless and becomes real with M5-09.
- Keys are delivered by the same function whether they come from the inspector or from Wayland, so the goldens cover
  the bubbling of the real path.
- The record label `name` is a deviation from the issue's `key` (see 2). The guide and SPEC use `name`.
