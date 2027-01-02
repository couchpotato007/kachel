#!/usr/bin/env bash
# The settings window by the mouse: a click on a page opens it, a click on a switch or a level changes it, a click on a choice
# opens its dropdown (a click outside closes the dropdown only), and a click on the search hint opens the search field.
source "$(dirname "$0")/lib.sh"

# slide_to NODE FRACTION: presses the pointer on the track of a slider (a drag that starts and ends there), at the given
# fraction of its width, as a mouse does. A click by the inspector is a press for a pick, which a level does not use.
slide_to() {
  local x y w h px py
  # The track is the Slider itself: its id is on the level too, whose box is wider (the words come after the track).
  read -r x y w h <<< "$(insp --json tree surface="$W" | python3 -c '
import json, sys
def walk(n):
    if n.get("type") == "Slider" and n.get("props", {}).get("id") == sys.argv[2]:
        return n["bounds"]
    for c in n.get("children", []):
        r = walk(c)
        if r:
            return r
b = walk(json.load(sys.stdin)["surfaces"][sys.argv[1]]["root"])
print(b["x"], b["y"], b["w"], b["h"])' "$W" "$1")"
  px=$(awk -v x="$x" -v w="$w" -v f="$2" 'BEGIN { printf "%d", x + w * f }')
  py=$(awk -v y="$y" -v h="$h" 'BEGIN { printf "%d", y + h / 2 }')
  insp pointer surface="$W" x="$px" y="$py" action=move >/dev/null; insp wait >/dev/null
  insp pointer surface="$W" x="$px" y="$py" action=down >/dev/null; insp wait >/dev/null
  insp pointer surface="$W" x="$((px + 8))" y="$py" action=move >/dev/null; insp wait >/dev/null
  insp pointer surface="$W" x="$px" y="$py" action=move >/dev/null; insp wait >/dev/null
  insp pointer surface="$W" x="$px" y="$py" action=up >/dev/null; insp wait >/dev/null
}

settings_start
settings_call settings open look >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)

slide_to look.corners-level 0.5
expect_text "a press on the slider of the corners sets them to the middle, 12 px" "$W" "12 px"

insp click surface="$W" node=#settings-rows-1 >/dev/null
insp wait >/dev/null
P=$(insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"')
expect_eq "a click on the floating choice opens its dropdown" "$([ -n "$P" ] && echo yes)" "yes"
expect_text "and the choice is not changed by the click" "$W" "attached"
insp click surface="$W" node=#settings-title >/dev/null
insp wait >/dev/null
expect_eq "a press outside closes the dropdown" "$(insp --json tree | grep -oE '"popup-[0-9]+"' | head -1)" ""

insp click surface="$W" node=#settings-pages-10 >/dev/null
insp wait >/dev/null
expect_text "a click on the about page opens it" "$W" "keys"

insp click surface="$W" node=#settings-pages-0 >/dev/null
insp wait >/dev/null
expect_text "and a click on the look page opens that" "$W" "corners"

insp click surface="$W" node=#settings-hint >/dev/null
insp wait >/dev/null
expect_node "a click on the search hint opens the search" "$W" settings-search

finish "the settings window by the mouse"
