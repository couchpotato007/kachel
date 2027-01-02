# 0109: Other buttons and the wheel

Status: proposed (decided by Claude, for review)

## Context

The tray (#271, ADR 0105) opens a menu on the right click and needs the wheel. The language has `on_click` and `on_drag`,
and both are the left button only. A program that wants the right button or the wheel would have to build it from pointer
events, which the language does not give it.

## Decision

1. `on_right_click = fn()` and `on_middle_click = fn()` are props of every element that takes `on_click`. They follow the
   rules of `on_click`: a press and a release of that button on the same element, the nearest ancestor with the prop, a
   wait while a handler is busy, and no call once the element is gone. A right or middle press has no pressed look, no
   focus change, no drag and no text cursor. It does not end a left drag that runs, and a right click over an element with
   only `on_click` does nothing.
2. `on_wheel = fn(w)` gets `{dx, dy}`, the way in px as a `Scroll` gets it (a notch is 48 px, positive is down and to the
   right). It is a prop of every element except `Scroll` and `TextField`. From the node under the pointer upwards, the first
   that is a `Scroll` which can still move that way, or an element with `on_wheel`, gets the wheel, and never both. While a
   handler is busy, the waiting wheels of one element are added up into one.
3. A right or middle press outside a popup with `on_dismiss` dismisses it, as the left button does.
4. Wayland maps BTN_RIGHT (0x111) and BTN_MIDDLE (0x112). Their press sets the input serial and the surface as the left
   press does, so their handlers may ask for an activation token. The wheel has no serial of its own: an `on_wheel` handler
   gets no token.
5. The inspector's `pointer` and `click` take `button` (`left` by default, `right`, `middle`). A reply names the node
   whose handler ran in `clicked`, and `button` when it is not the left one. `scroll` drives `on_wheel`.

Three props rather than one `on_button` with a number: the reader sees what an element does, and a button without a handler
is no event at all.

## Alternatives

- One `on_button = fn(b)` with the button as a number or a name: a case that is not handled is silent, and no reader sees
  which buttons an element takes.
- `on_wheel` on `Scroll` only: an element that takes the wheel without a `Scroll` would need one around it.
