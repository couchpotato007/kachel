#!/usr/bin/env bash
# A list near the foot of the window opens upwards: the motion choice sits low on the look page, so at a short window its list
# lies above the row, inside the window; at the default height the same list opens below the row.
source "$(dirname "$0")/lib.sh"

settings_start
settings_call settings open look >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)

key() { insp key surface="$W" key="$1" >/dev/null; insp wait >/dev/null; }
popup() { insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"'; }
# box SURFACE: the place and the size of a popup surface in its window, as "x y w h".
box() { insp --json tree | python3 -c '
import json, sys
s = json.load(sys.stdin)["surfaces"][sys.argv[1]]
print(s["position"]["x"], s["position"]["y"], s["size"]["w"], s["size"]["h"])' "$1"; }
# window_h: the height of the window.
window_h() { insp --json tree | python3 -c '
import json, sys
print(json.load(sys.stdin)["surfaces"][sys.argv[1]]["size"]["h"])' "$1"; }
# open_motion: the motion choice is the tenth row of the look page; Enter opens its list.
open_motion() {
  key Return
  for _ in $(seq 9); do key Down; done
  key Return
  settle
  P=$(popup)
}

insp window surface="$W" action=resize width=860 height=520 >/dev/null; settle
open_motion
row=$(bounds_of "$W" settings-rows-9)
read -r px py pw ph <<< "$(box "$P")"
read -r rx ry rw rh <<< "$row"
expect_eq "the list of the motion opens at a short window" "$([ -n "$P" ] && echo yes || echo no)" "yes"
expect_eq "the list opens upwards: its foot is above the row" \
  "$(awk -v a="$py" -v b="$ph" -v r="$ry" 'BEGIN { print (a + b <= r) ? "yes" : "no" }')" "yes"
expect_eq "the list stays inside the window" \
  "$(awk -v a="$py" -v b="$ph" -v h="$(window_h "$W")" 'BEGIN { print (a >= 0 && a + b <= h) ? "yes" : "no" }')" "yes"

insp key surface="$P" key=Escape >/dev/null; insp wait >/dev/null
expect_eq "Escape closes the list" "$(popup)" ""

insp window surface="$W" action=resize width=860 height=640 >/dev/null; settle
open_motion
row=$(bounds_of "$W" settings-rows-9)
read -r py_x py py_w py_h <<< "$(box "$P")"
read -r rx ry rw rh <<< "$row"
expect_eq "at the default height the same list opens below the row" \
  "$(awk -v a="$py" -v r="$ry" -v h="$rh" 'BEGIN { print (a >= r + h) ? "yes" : "no" }')" "yes"

finish "the list opens upwards near the foot"
