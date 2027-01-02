#!/usr/bin/env bash
# The toasts by mouse: the notifications that come in show as a stack at the top right of the focused monitor, newest on
# top, at most four and then "+N more". A click runs the default action and closes the toast, a middle click closes one,
# a right click closes all, and a pointer on a toast holds its time until it leaves.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/notifications.json"
insp clock.advance by=900 >/dev/null
insp wait >/dev/null

T=$(surface_of toasts)
expect_in "the stack is a panel of its own" "$T" "panel-"
expect_text "the newest notification is on top" "$T" "Fourth message"
expect_text "a notification shows its program as the title of its frame" "$T" "mail"
expect_text "its text is its first line, and its second one shows too" "$T" "Server is down"
expect_text "the rest are counted" "$T" "+3 more"
expect_no_text "the oldest one is not on the screen" "$T" "Lunch at noon?"
expect_text "an action is a button with its label" "$T" "Ignore"
expect_node "the critical one is in the stack" "$T" toast-2

# The place: the first toast's frame stands 8 px below the bar and 8 px from the right edge of the monitor. The panel's
# position is the scene's, and a node's bounds are in its panel's coordinates, so the frame's place adds the two. The bar
# is at the top of the monitor, as wide as the monitor.
GEO=$(insp --json tree | python3 -c '
import json, sys
d = json.load(sys.stdin)
panel, surfaces = sys.argv[1], d["surfaces"]
px, py = surfaces[panel]["position"]["x"], surfaces[panel]["position"]["y"]
bar = surfaces["bar-DP-1"]
found = []
def walk(n):
    if isinstance(n, dict):
        if str(n.get("id", "")).startswith("toast-") and "bounds" in n:
            found.append(n["bounds"])
        for v in n.values():
            walk(v)
    elif isinstance(n, list):
        for v in n:
            walk(v)
walk(surfaces[panel]["root"])
first = min(found, key=lambda b: b["y"])
print(int(px + first["x"] + first["w"]), int(py + first["y"]), int(bar["size"]["w"]), int(bar["size"]["h"]))
' "$T")
read -r frame_right frame_top monitor_right bar_bottom <<<"$GEO"
expect_eq "the first frame stands 8 px below the bar" "$frame_top" "$((bar_bottom + 8))"
# The panel starts at the bottom of the bar, so that the title on the top edge of the first frame has room above it, inside
# the panel: the title is half above the frame.
panel_top=$(insp --json tree | python3 -c '
import json, sys
print(int(json.load(sys.stdin)["surfaces"][sys.argv[1]]["position"]["y"]))' "$T")
expect_eq "the panel starts at the bottom of the bar, so that the title has its room" "$panel_top" "$bar_bottom"
expect_eq "and 8 px from the right edge of the monitor" "$((monitor_right - frame_right))" "8"

# The toasts are drawn in the face of the look, as every surface is.
expect_in "the toasts are in the font of the look" "$(insp --json tree surface="$T")" '"font":"Cascadia Mono"'
expect_eq "no text of the toasts is in another font" "$(insp --json tree surface="$T" | grep -o '"font":"[^"]*"' | grep -vc 'Cascadia Mono')" "0"

# The history counts what came in: the pill of the bar shows the unread ones.
expect_text "the bar counts the unread notifications" bar-DP-1 "• 7"

# A click on a toast with a default action runs it and closes it.
insp click surface="$T" node=#toast-7 >/dev/null
insp wait >/dev/null
expect_no_node "a click on a toast closes it" "$T" toast-7
expect_in "and runs its default action, which the sender hears" "$(grep -F ActionInvoked "$FAKE_LOG")" '"default"'

# A middle click closes one toast.
expect_node "the toast of the clock is there before the middle click" "$T" toast-3
insp click surface="$T" node=#toast-3 button=middle >/dev/null
insp wait >/dev/null
expect_no_node "a middle click closes the toast" "$T" toast-3

# A pointer on a toast holds its time: the clock goes on, and the toast stays until the pointer leaves.
c=$(centre_of "$T" toast-5)
insp pointer surface="$T" x=$(echo "$c" | cut -d' ' -f1) y=$(echo "$c" | cut -d' ' -f2) action=move >/dev/null
insp clock.advance by=20000 >/dev/null
insp wait >/dev/null
expect_node "under the pointer the toast stays past its time" "$T" toast-5
insp pointer surface="$T" x=$(echo "$c" | cut -d' ' -f1) y=$(echo "$c" | cut -d' ' -f2) action=leave >/dev/null
insp clock.advance by=20000 >/dev/null
insp wait >/dev/null
expect_no_node "after the pointer leaves it goes on with its time" "$T" toast-5

# A right click closes all the toasts.
insp click surface="$T" node=#toast-2 button=right >/dev/null
insp wait >/dev/null
expect_no_node "a right click closes every toast" "$T" toast-2
expect_no_node "and the stack is gone" "$T" toasts-more

finish "the toasts by mouse"
