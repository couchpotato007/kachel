#!/usr/bin/env bash
# A monitor that is unplugged loses its bar, and the bar comes back when the monitor is plugged in again.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-plug.json" --fake time="$FAKES/clock.json"

expect_in "both monitors have a bar at the start" "$(insp tree)" "surface bar-DP-2"

insp clock.advance by=1500 >/dev/null  # the fake unplugs DP-2 after 1000 ms
tree=$(insp tree)
expect_in "the first monitor keeps its bar" "$tree" "surface bar-DP-1"
expect_not_in "the bar of the unplugged monitor is closed" "$tree" "surface bar-DP-2"

insp clock.advance by=1000 >/dev/null  # the fake plugs DP-2 again after 2000 ms
tree=$(insp tree)
expect_in "the bar comes back with the monitor" "$tree" "surface bar-DP-2"
expect_node "its workspaces are there again" bar-DP-2 ws-2

finish
