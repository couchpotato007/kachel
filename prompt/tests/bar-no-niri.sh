#!/bin/bash
# Without niri the bar shows the clock and nothing else (a passive tray item shows nothing), and the run reports no error and no warning.
source "$(dirname "$0")/lib.sh"

unset NIRI_SOCKET  # a session of niri would otherwise connect the shell to it

start_shell "$ROOT" --fake dbus="$FAKES/tray-passive.json" --fake time="$FAKES/clock.json"

tree=$(insp tree)
expect_in "there is one bar, on the headless output" "$tree" "surface bar-HEADLESS-1"
expect_not_in "there is no bar for a monitor of niri" "$tree" "surface bar-DP"
expect_text "the bar shows the clock" bar-HEADLESS-1 "14:32"
expect_no_node "there are no workspace marks" bar-HEADLESS-1 ws-1

problems=$(cat "$LOG")
expect_eq "the run prints nothing to stderr" "$problems" ""

finish
