#!/usr/bin/env bash
# The tiles of the overview: 200 px wide; the icon at the left in the vertical middle, the title beside it and the app id
# under the title, the two lines together in the middle of the tile (the space above and below is the same, to 1 px); with no
# icon the text takes its place at the padding. The accent line of the focused window is inset from the corners and stands a
# little above the foot.
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
export KACHEL_ICON_DIRS="$FAKES/icons"
export XDG_STATE_HOME="$TMP/state"
start_shell "$ROOT" --fake niri="$FAKES/niri-seven.json" --fake time="$FAKES/clock.json"

ov() { insp --json find id=overview-body | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }
kachel call --socket "$SOCK" overview toggle >/dev/null 2>&1
settle
o=$(ov)

# The box of a node as "x y w h" (the bounds of the tree, in logical pixels).
box() { bounds_of "$o" "$1" | sed 's/\.[0-9]*//g'; }
field() { echo "$1" | awk -v n="$2" '{print $n}'; }

read -r tx ty tw th <<< "$(box overview-win-2)"
expect_eq "a tile is 200 px wide" "$tw" "200"

read -r ix iy iw ih <<< "$(box overview-icon-2)"
read -r xx xy xw xh <<< "$(box overview-text-2)"
expect_eq "the icon stands at the left of the tile, at the padding" "$ix" "$(( tx + 12 ))"
expect_eq "the text stands beside the icon" "$([ "$xx" -gt "$(( ix + iw ))" ] && echo yes)" "yes"
expect_eq "the icon is in the vertical middle of the tile, to 1 px" "$(( (iy + ih / 2) - (ty + th / 2) ))" "0"
above=$(( xy - ty )); below=$(( (ty + th) - (xy + xh) ))
expect_eq "the title and the app id are in the middle: the space above and below is the same, to 1 px" \
  "$(( above - below < 2 && below - above < 2 ))" "1"
expect_text "the app id is under the title" "$o" "firefox"

# A window without an icon (no app id) keeps its text at the padding: no hole where the icon would be.
stop_shell
start_shell "$ROOT" --fake niri="$FAKES/niri-long.json" --fake time="$FAKES/clock.json"
kachel call --socket "$SOCK" overview toggle >/dev/null 2>&1
settle
o=$(ov)
read -r tx ty tw th <<< "$(box overview-win-4)"
read -r xx xy xw xh <<< "$(box overview-text-4)"
expect_eq "without an icon the text starts at the padding of the tile" "$xx" "$(( tx + 12 ))"
expect_no_node "and there is no icon node" "$o" "overview-icon-4"

# The accent line of the focused window: inset from the corners (the radius of the tile), a little above the foot (4 px).
read -r tx ty tw th <<< "$(box overview-win-2)"
read -r fx fy fw fh <<< "$(box overview-focus-2)"
expect_eq "the accent line starts at the radius of the tile, not at its corner" "$(( fx - tx ))" "12"
expect_eq "and ends at the radius on the other side" "$(( (tx + tw) - (fx + fw) ))" "12"
expect_eq "the accent line stands 4 px above the foot of the tile" "$(( (ty + th) - (fy + fh) ))" "4"

stop_shell
finish "the tiles of the overview"
