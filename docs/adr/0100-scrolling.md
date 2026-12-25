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
