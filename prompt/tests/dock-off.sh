#!/usr/bin/env bash
# The dock is off until the user switches it on: no surface, no icon and no program list, and `dock focus` says why.
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
start_shell "$ROOT" --fake niri="$FAKES/niri-dock.json" --fake time="$FAKES/clock.json"

expect_no_node "the dock has no surface on the first monitor" bar-DP-1 "dock-pill"
expect_no_node "the dock has no surface on the second monitor" bar-DP-2 "dock-pill"
expect_eq "the dock has no panel of its own" "$(insp --json find id=dock-DP-1 | grep -c '"matches":\[{')" "0"
expect_in "dock focus says that the dock is off" "$(settings_call dock focus 2>&1)" "the dock is off"
expect_status "dock focus is an error when the dock is off" "$(settings_call dock focus >/dev/null 2>&1; echo $?)" "1"

finish "the dock is off until the user switches it on"
