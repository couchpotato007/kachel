# 0096: Dragging an element

Date: 2026-12-24 · Status: accepted (decided by the user in the M11 grilling session: dragging is a general capability of every
element). The points under "Details" are proposed (decided by Claude, for review).

## Context
The arrangement editor moves monitors with the mouse. Kachel has `on_click`, `on_hover` and `on_key`, but nothing that follows a pressed
pointer. A slider (volume, M12) needs the same.

## Decision
1. **`on_drag` is a prop of every element**, for the left button. Snapping, limits and what is moved are program code.
2. **There is no drag and drop** between elements or programs.

## Details (proposed by Claude, for review)
- The handler gets a record with the phase (start, move, end, cancel), the way since the press, and the pointer's position in the element
  at the press. The way is measured on the surface, so it stays right while the element itself moves.
- A drag starts after 4 logical pixels. Below that the press is a click; a drag never clicks.
- The nearest element with `on_drag` at the press, itself or an ancestor, keeps the drag until the button is released, also outside of
  the element and of the surface.
- While a handler is busy, waiting moves are joined into the newest one. Start, end and cancel are never dropped.
- When the element or its surface goes away, or the pointer is lost, the drag is cancelled. An element that is gone gets no call.
- The inspector needs no new method: `pointer` with `down`, `move` and `up` drives a drag.

## Alternatives
- Raw events for press, move and release: every program would write the threshold and the capture again.
- Moving the element on the render side without the program: smooth while a handler is busy, but snapping could not be program code.
