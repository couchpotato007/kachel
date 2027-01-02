#!/usr/bin/env bash
# A press on the bar beside a module closes the open panel: the bar fills its 36 px, so the press reaches it there.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
s1=$(stage_of DP-1)
expect_num "the bar is 36 px high" "$(bounds_of bar-DP-1 bar | awk '{ print $4 }')" "36"

insp click surface=bar-DP-1 node=#control-pill >/dev/null
insp wait >/dev/null
expect_node "the control center is open" "$s1" tile-do-not-disturb

insp click surface=bar-DP-1 x=700 y=4 >/dev/null
insp wait >/dev/null
expect_no_node "a press on the bar beside a module closes the panel" "$s1" tile-do-not-disturb

finish "a press on the bar closes the panel"
