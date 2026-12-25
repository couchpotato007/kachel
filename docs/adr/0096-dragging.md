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

### Settled in #237
- The argument is `{phase, dx, dy, x, y}`: `phase` is the prelude enum `Drag` (`DragStart`, `DragMove`, `DragEnd`, `DragCancel`; `Start` and
  `End` belong to `Align`), `dx` and `dy` are the way since the press, `x` and `y` the place of the press in the element, all `Length`.
- `DragStart` already carries the way that started the drag. A release far from the press without a move between is a start and an end.
- `on_drag` does not change which element a click belongs to: a button inside a draggable row is clicked below 4 px, and above it the row
  is dragged and nothing is clicked. A drag also leaves the keyboard focus where it is.
- Waiting moves are joined by the program when it takes the messages of the render side, so a busy handler costs one more call at most.
- The way is measured on the surface. A popup that is opened again elsewhere cancels the drag; a panel that is moved keeps it, but its
  own movement then counts into the way, so a panel that is dragged by itself is not supported.
- The reply of `pointer` has `dragged` with the path and the last phase, only when the action caused one.
- A pointer that is unplugged lets go of what it hovered, pressed or dragged; before, it stayed.

### Measured in #244
The editor of `examples/bar` on a headless sway with lavapipe, one output of 1920 x 1080, two cores (release, JIT); a monitor is dragged with 53 moves per
second:

| | VmRSS | CPU |
|---|---|---|
| idle, only the bar | 137 MB | 0.0 % |
| the editor is open | 150 MB | 0.0 % |
| dragging | 154 MB | 138 % of one core |
| idle after the drag | 156 MB | 0.0 % |

During the drag the program takes 8 % and the render threads 25 %. The other 105 % are lavapipe, which paints on the CPU what a GPU does.

## Alternatives
- Raw events for press, move and release: every program would write the threshold and the capture again.
- Moving the element on the render side without the program: smooth while a handler is busy, but snapping could not be program code.
