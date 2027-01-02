#!/usr/bin/env bash
# The list of the tray with many items: its rows are in a scroll that follows the keyboard cursor, and its line of keys at the
# foot is whole (the words "Enter" and "Esc close" are inside the panel, not cut at its right edge).
source "$(dirname "$0")/lib.sh"

# inside INNER OUTER: whether the box INNER ("x y w h") lies inside the box OUTER, to the half pixel.
inside() {
  awk -v a="$1" -v b="$2" 'BEGIN {
    split(a, p, " "); split(b, q, " ")
    ok = p[1] >= q[1] - 0.5 && p[2] >= q[2] - 0.5 && p[1] + p[3] <= q[1] + q[3] + 0.5 && p[2] + p[4] <= q[2] + q[4] + 0.5
    print ok ? "yes" : "no" }'
}

start_shell "$ROOT" --fake dbus="$FAKES/tray-list-many.json" --fake time="$FAKES/clock.json"
insp clock.advance by=500 >/dev/null
insp clock.advance settle=true >/dev/null

kachel call --socket "$SOCK" tray focus >/dev/null 2>&1
expect_status "tray focus answers with many items" "$?" "0"
insp wait >/dev/null
insp clock.advance settle=true >/dev/null
panel=$(stage_of HEADLESS-1)
expect_in "the list is open on the stage" "$panel" "panel-"

# The line of keys lies inside the frame of the panel, which is the clipped body of the stage.
frame=$(node_box "$panel" panel-body)
status=$(node_box "$panel" status)
expect_in "the line of keys has bounds" "$status" " "
expect_eq "the line of keys, with Esc close, is inside the frame" "$(inside "$status" "$frame")" "yes"
expect_text "the line of keys shows Esc close" "$panel" "close"

# The cursor goes to the last item: its row, where it is painted, is in the view of the list's scroll.
insp key surface="$panel" key=End >/dev/null
insp wait >/dev/null
insp clock.advance settle=true >/dev/null
view=$(node_box "$panel" tray-list-scroll)
expect_in "the list has a scroll" "$view" " "
last=$(node_box "$panel" tray-list-13)
expect_eq "the last item is in the view after End" "$(inside "$last" "$view")" "yes"

insp key surface="$panel" key=Home >/dev/null
insp wait >/dev/null
insp clock.advance settle=true >/dev/null
first=$(node_box "$panel" tray-list-0)
expect_eq "the first item is in the view after Home" "$(inside "$first" "$(node_box "$panel" tray-list-scroll)")" "yes"

finish
