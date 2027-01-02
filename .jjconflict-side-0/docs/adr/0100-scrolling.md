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

### Settled in #253 (proposed by Claude, for review)
1. Props `bar_width` (default 4px; 0px is no bar) and `bar_color` (default: the inherited `color` at 40 % of its alpha).
   Both glide with `~` and may stand in blocks; a value that is not set is never animated.
2. The bar is the thumb only. The render side paints it after the children, outside their clip. It takes no room in the
   layout and is there only when the content is longer than the box by more than 0.5 px.
3. Geometry in logical px, before the transforms: the track is the end edge of the box with an inset of 2 px on all
   sides, so its length is the visible size minus 4. The thumb is `track * visible / content` long, at least 24 px and
   at most the track. One function gives the rectangle to painting, the scene and the hit test.
4. Scene: `scroll.bar` is `{x, y, width, height}` in the coordinates of `painted`, or null when there is no bar.
5. A press on the thumb, widened across the axis to at least 12 px towards the inside, starts a drag of the bar: no
   click, no `on_drag`, no change of the focus, and nothing goes to the program. A press beside the thumb goes to the
   content. The offset follows the pointer, also outside the surface, and the release ends the drag without a click. The
   innermost `Scroll` whose thumb is under the point wins.
6. Keys that no `on_key` took, with no Ctrl, Alt, Super or Shift: Up and Down (Left and Right on a horizontal one) move
   48 px; Page Up and Page Down 90 % of the visible size; Home and End to the ends. The keypad names count too. The
   taker is the innermost `Scroll` above the focus that can still move that way; without a focus, or with a focus in no
   `Scroll`, the first one in tree order that can. A leaving `Scroll` takes no key. A repeat scrolls too.
7. When an `on_key` is in the way, the key waits for the program's answer, as a Tab does (ADR 0101, point 4). Its
   default action is the scroll. A handler that takes the key, or panics, keeps the place. A key that no `Scroll` could
   take does not wait.
8. A focus moved by Tab is scrolled into view: for each `Scroll` above the node, innermost first, the offset moves by
   the least way that shows the whole box of the node. A box longer than the visible part is shown from its start. A
   click does not scroll.
9. The inspector's `key` replies `scrolled` as the method `scroll` does, null when nothing moved.
10. All of it is a frame of the render side without the program, except the answer to a key (point 7). The hover is
   found again after a key or a Tab scrolls.
11. Bar: a thumb that a sibling covers takes no press; a Leave ends the drag; the hover rests while the bar is dragged.
   It is found at the press and again at the release.
12. Keys: with a focus inside a `Scroll`, only the `Scroll`s above the focus are candidates, with no fall back to tree
   order. The taker is looked up again when the program has answered. Only a key that some `Scroll` can take waits.

### Settled in #286 (proposed by Claude, for review)
1. `in_view: bool` (default false) is a prop of every built-in element, next to `focusable`. It is not animatable and may not
   stand in a modifier block, as `focusable` may not. A component has none.
2. Rule: after a layout, the elements with `in_view = true` that are new as such are candidates, and the first in tree order
   among them is scrolled into view (`show_in`, the same way as a Tab focus, point 8 of #253). An element is new when it was
   not `in_view` in the shown tree before, when it did not exist there, or when its place in the content of its innermost
   `Scroll` (its layout box less the origin of that `Scroll`, without the offset) or its size changed. Otherwise nothing
   moves, so a wheel that moved a `Scroll` away is not undone by an unrelated frame, nor by the frames of a run elsewhere. A leaving element does not count, and
   an element with no `Scroll` above it is never new. The rule holds in panels and popups too; one that leaves keeps what it shows.
3. It happens in the frame that lays the tree out, before the painting, with the offsets limited by that layout. It does
   not change the focus. The offsets are kept with the surface as for any `Scroll`; the hover is found again on `show`.
4. Why a property and not a function call: `in_view` is a state of the tree, as `focusable` is, not an event. The program
   needs no handle to the element, and the render side sees the change in the tree it receives, also for a hot reload
   (which keeps an element that was in view and so does not move it).

### Measured again in #286

The same list (a Row with a fill, a `hover` and two texts, in a `Scroll` of 400 px), 60 wheel steps of 48 px per run, JIT,
release build, headless. Median `cpu_us` over the scrolling frames, the middle one of 3 runs (single runs in brackets):

| A frame while scrolling, CPU | 100 entries | 1000 entries |
|---|---|---|
| before #286 | 1.7 ms | 26.1 ms |
| with the `in_view` step | 1.7 ms | 27.0 ms (25.9, 33.2, 27.0) |
| with the state of nodes at rest kept | 1.0 ms (1.3, 1.0, 1.0) | 18.1 ms (18.1, 19.1, 18.0) |

The phases at 1000 entries before the last row: `Motion::step` 15.8 ms, `resolve` (the styles of all nodes) 4.5 ms, `bare`
(the copy of the tree) 1.5 ms, `paint_with` 1.3 ms, `lay_out` 1.2 ms, `mark_snapshot` 0.8 ms, the painter 0.5 ms. So the
children outside the visible part are not what costs: painting only the visible ones would save at most 1.3 ms.

`Motion::step` built the state of every field of every node again in each frame, although nothing ran. Now a node whose
style asks for the values it has and that has no run keeps its state (`at_rest`), and the state is keyed by the shared
identity instead of new strings. This helps every frame that restyles, not only a scrolling one. A frame that scrolls 1000
entries is still a little late at 60 Hz (16.7 ms), one of several hundred is not. A frame that only moves the offset without
a restyle was not made: a wheel moves entries under the pointer, so the hover changes and the styles are needed anyway.

### Measured with 1,000 entries (#253)

An entry is a `Row` with a fill, a `hover` look and two texts; the `Scroll` is 400 px high. Release build, headless,
lavapipe, Intel N100 with 2 cores for the container. Medians of 3 to 5 runs, JIT / interpreter. "CPU" is `cpu_us` of the
frame log.

| Entries | 100 | 1,000 |
|---|---|---|
| First frame, CPU | 6.7 / 5.4 ms | 50 / 49 ms |
| A frame while scrolling, CPU, median | 1.4 / 1.4 ms | 23.8 / 23.3 ms |
| The same, 95th percentile | 1.8 / 2.0 ms | 28.4 / 32.9 ms |
| A filter that leaves 10 entries, CPU | 1.0 / 0.7 ms | 7.7 / 7.0 ms |
| All entries again, CPU | 2.0 / 2.2 ms | 28.5 / 27.2 ms |
| Memory (Pss) | 14 / 21 MB | 66 / 73 MB |
| CPU at rest over 5 s | not measured | 0 % / 0 % |

The first frame and the filter with the interpreter scattered by more than 20 % between runs; take them as an order of
size.

- 100 entries are no problem. 1,000 entries work, but scrolling them is not smooth here: 23 ms is more than the 16.7 ms
  of a frame at 60 Hz.
- A frame that only scrolls changes no node and reuses the layout, but its cost still grows with the number of entries,
  faster than linearly. Which step causes it was not profiled.
- An entry costs about 0.05 MB.

Proposal: M12 stays with building all children. The lists of M12 (pictures, settings) have far fewer entries. When a
list of many hundred entries comes (the launcher of M14), first profile the frame that only scrolls and make its cost
follow the visible part; that needs no change of the language. Building only the visible children comes after that, and
only if building or memory is then the problem.
