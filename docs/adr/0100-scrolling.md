# 0100: The element `Scroll`

Date: 2026-12-25 · Status: accepted (decided by the user in the M12 grilling session: an element with wheel, touchpad, keyboard and a
bar that the program can restyle). The points under "Details" are proposed (decided by Claude, for review).

## Context
Content that is larger than its surface is cut off. Axis events of the pointer are ignored (ADR 0032). Lists of pictures, settings and
search results need scrolling.

## Decision
1. **`Scroll` is an element** that shows a part of its content and scrolls along one axis, vertical by default.
2. **Wheel, touchpad and keyboard** move it. A thin bar shows the place; the program can change its look.
3. **It paints only what is visible, but builds all children.** Whether long lists need more is decided after a measurement with 1,000 entries.

## Details (proposed by Claude, for review)
- The offset belongs to the render side, so scrolling stays smooth while a handler is busy (ADR 0078).
- The innermost `Scroll` under the pointer that can still move in the direction takes the event; otherwise the next one outside gets it.
- Hit testing, popups and `on_drag` use the scrolled place. What is cut off takes no pointer.
- An element that gets the focus is scrolled into view.
- The offset is kept across a hot reload and limited again when the content shrinks.
- The bar can be dragged. The scene shows offset, visible size and content size.
- The inspector gets a `scroll` method, which SPEC 11 already names.

## Alternatives
- A property `overflow` on every container: shorter, but the bar, its look and the axis would be properties of all elements.
- Building only the visible children: needs heights known in advance, and state in children that come and go. Not before it is measured.

### Settled in #252 (proposed by Claude, for review)
1. `Scroll` takes the props of a container and `horizontal: bool` (default false). Its children lie along its axis, as
   in a `Column` or a `Row`, and do not shrink along it. A `Scroll` may be smaller than its content.
2. The offset is one number, at least 0, in logical px. The render side keeps it by node identity, never the program. It
   is limited to the content minus the visible size, again after every layout. A leaving `Scroll` keeps its offset until
   it is gone; one that comes back later starts at 0.
3. The offset moves only the painted place. `bounds` stays the layout, so a scroll needs no new layout.
4. The visible area is the painted box of the `Scroll`. Its children are cut to it by a rectangle in the draw list;
   rounded corners do not round the cut. Each command wholly outside the cut is dropped, so a shader out of sight costs
   no frame.
5. Hit testing, focus by click and drag take a point below a `Scroll` only inside its painted box. A popup is anchored
   to the scrolled box of its anchor. A click needs its press and its release inside every `Scroll` above the node.
6. A scroll event has a point and a way in logical px, positive towards the end. The `Scroll`s under the point are asked
   from the innermost out; the first that can still move along its axis takes all of it. `dy` moves vertical ones; a
   horizontal one takes `dy` only where no vertical one is under the point. The hover is found again after a move.
7. A scroll is drawn as a frame of the render side without the program, as a hover is, so it stays smooth while a
   handler is busy.
8. The scene node of a `Scroll` has `scroll: {axis, offset, visible, content}`.
9. The inspector method `scroll {surface, x, y | node, dx?, dy?}` replies `{"scrolled", "hovered"}`; `scrolled` names
   the node that moved and its offset, or is null. `record` takes it as `do`.
10. A hot reload keeps the offsets with the surface, by identity, and limits them by the first layout.

The bar, the keyboard and the focus that brings a child into view follow in #253.
