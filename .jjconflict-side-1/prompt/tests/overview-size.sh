#!/usr/bin/env bash
# The overview with many windows and long titles: forty windows on two monitors keep the overview within 80 % of the
# monitor's width and within its height, the lines scroll and the texts do not reach past the frame; titles of 80
# characters are shown in their tiles, and a window without a title or an app id still has its words.
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
ov() { insp --json find id=overview-body | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }

start_shell "$ROOT" --fake niri="$FAKES/niri-forty.json" --fake time="$FAKES/clock.json"
kachel call --socket "$SOCK" overview toggle >/dev/null 2>&1
settle
o=$(ov)
read -r _ _ bw bh <<< "$(bounds_of "$o" overview-body)"
expect_eq "the overview is at most 80 % of the monitor's width (1536 px)" "$(awk -v w="$bw" 'BEGIN{print (w <= 1536) ? "yes" : "no"}')" "yes"
read -r _ _ lw lh <<< "$(bounds_of "$o" overview-lines)"
expect_eq "the lines are at most 80 % of the monitor's height, so they scroll" "$(awk -v h="$lh" 'BEGIN{print (h <= 864) ? "yes" : "no"}')" "yes"
expect_node "a window far down the list is there" "$o" "overview-win-139"
expect_text "a tile shows the title of its window, cut where it is long" "$o" "window number 3 with a longer title 21"
expect_eq "no node reaches past the width of the overview" "$(overflow_of "$o")" ""
stop_shell

start_shell "$ROOT" --fake niri="$FAKES/niri-long.json" --fake time="$FAKES/clock.json"
kachel call --socket "$SOCK" overview toggle >/dev/null 2>&1
settle
o=$(ov)
expect_text "an 80 character title is one text of its tile" "$o" "$(printf 'z%.0s' $(seq 1 80))"
expect_node "a window with no title is shown, as its app id or as window" "$o" "overview-win-3"
expect_eq "no node reaches past the width with long titles" "$(overflow_of "$o")" ""
stop_shell

finish "the overview with many windows and long titles"
