#!/usr/bin/env bash
# Two monitors: one bar per monitor, each with the workspaces of its own monitor, the clock, and the title
# of the focused window on the monitor that has the focus only.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"

tree=$(insp tree)
expect_in "the first monitor has a bar" "$tree" "surface bar-DP-1"
expect_in "the second monitor has a bar" "$tree" "surface bar-DP-2"
expect_not_in "no bar on a monitor that is not there" "$tree" "HEADLESS"

expect_node "the first monitor shows its workspace 1" bar-DP-1 ws-1
expect_node "the first monitor shows its workspace 3" bar-DP-1 ws-3
expect_node "the second monitor shows its workspace 2" bar-DP-2 ws-2
expect_no_node "the second monitor has no workspace 3" bar-DP-2 ws-3

expect_text "the clock of the first monitor" bar-DP-1 "14:32"
expect_text "the clock of the second monitor" bar-DP-2 "14:32"
expect_text "the title of the focused window is on the focused monitor" bar-DP-1 "browser"
expect_no_text "the title is not on the other monitor" bar-DP-2 "browser"

finish
