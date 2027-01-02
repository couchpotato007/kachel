#!/usr/bin/env bash
# The menu of a tray item with many rows: the rows scroll, and the cursor's row is in the view when the keys move it to the
# last row. The line of keys at the foot stays whole.
source "$(dirname "$0")/lib.sh"

inside() {
  awk -v a="$1" -v b="$2" 'BEGIN {
    split(a, p, " "); split(b, q, " ")
    ok = p[1] >= q[1] - 0.5 && p[2] >= q[2] - 0.5 && p[1] + p[3] <= q[1] + q[3] + 0.5 && p[2] + p[4] <= q[2] + q[4] + 0.5
    print ok ? "yes" : "no" }'
}

start_shell "$ROOT" --fake dbus="$FAKES/tray-menu-long.json" --fake time="$FAKES/clock.json"
insp clock.advance by=200 >/dev/null
insp clock.advance settle=true >/dev/null

insp click surface=bar-HEADLESS-1 node=#tray-network button=right >/dev/null
insp wait >/dev/null
insp clock.advance settle=true >/dev/null
panel=$(stage_of HEADLESS-1)
expect_in "the menu is open on the stage" "$panel" "panel-"

frame=$(node_box "$panel" panel-body)
status=$(node_box "$panel" status)
expect_eq "the line of keys is inside the frame at the start" "$(inside "$status" "$frame")" "yes"

insp key surface="$panel" key=End >/dev/null
insp wait >/dev/null
insp clock.advance settle=true >/dev/null
view=$(node_box "$panel" tray-menu-rows)
expect_in "the rows are in a scroll" "$view" " "
cursor=$(node_box "$panel" tray-menu-cursor)
expect_eq "the cursor's row is in the view after End" "$(inside "$cursor" "$view")" "yes"
expect_eq "the line of keys is still inside the frame" "$(inside "$(node_box "$panel" status)" "$frame")" "yes"

finish
