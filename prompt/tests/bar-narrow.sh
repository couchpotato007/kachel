#!/usr/bin/env bash
# A narrow monitor (300 px wide, a real output of the fake niri): the slots of the bar do not overlap, the title shrinks
# first, and a module that the room does not hold is left out of the centre, while the right group stays at the edge.
source "$(dirname "$0")/lib.sh"

# The fake niri with its output made narrow: the copy is in the scratch folder of the test, the fake itself is not changed.
sed 's/"width": 1920/"width": 300/g' "$FAKES/niri-one.json" > "$TMP/niri-narrow.json"
# The load is in the centre group, so the narrow rule has a centre module to leave out.
export XDG_CONFIG_HOME="$TMP/config"
mkdir -p "$XDG_CONFIG_HOME/bar" "$XDG_CONFIG_HOME/kachel"
echo '{"modules":[{"name":"load","group":"centre"}],"position":"top","hide":false}' > "$XDG_CONFIG_HOME/bar/settings.json"
start_shell "$ROOT" --fake niri="$TMP/niri-narrow.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/battery.json" --fake system="$FAKES/system.json"

expect_in "the bar is as wide as the narrow monitor" "$(insp --json tree surface=bar-DP-1)" '"w":300.0'

# The slots from the left: prompt, workspaces, title; from the right: the clock pill at the edge.
left_end=$(bounds_of bar-DP-1 title | awk '{ print $1 + $3 }')
title_w=$(bounds_of bar-DP-1 title | awk '{ print $3 }')
clock_x=$(bounds_of bar-DP-1 clock-pill | awk '{ print $1 }')
expect_in "the title is still in the bar, and it is shrunk" "$(insp --json tree surface=bar-DP-1)" '"id":"title"'
expect_in "the title is narrower than at full width" \
  "$(awk -v w="${title_w:-999}" 'BEGIN { print (w < 420 ? "yes" : "no") }')" "yes"
expect_in "the title ends before the clock pill begins: no overlap" \
  "$(awk -v e="${left_end:-0}" -v c="${clock_x:-0}" 'BEGIN { print (e <= c + 0.01 ? "yes" : "no") }')" "yes"
expect_in "the clock pill stays inside the narrow monitor" \
  "$(awk -v c="${clock_x:-0}" 'BEGIN { print (c >= 0 ? "yes" : "no") }')" "yes"
expect_no_node "the centre has no room: the load is left out of the bar" bar-DP-1 load
expect_eq "the clock pill stays at the right edge" "$(bounds_of bar-DP-1 clock-pill | awk '{ print $1 + $3 }')" "286"
expect_text "the title keeps its text at the narrow width" bar-DP-1 "browser"
stop_shell
finish
