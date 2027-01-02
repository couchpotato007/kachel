#!/bin/bash
# Without niri the bar shows the clock and nothing else, and the run reports no error and no warning.
source "$(dirname "$0")/lib.sh"

unset NIRI_SOCKET  # a session of niri would otherwise connect the shell to it

# The polkit agent asks the bus for polkit, which a bus without services answers silently: a run with no bus warns (W0021).
start_shell "$ROOT" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/polkit-dbus-none.json"

tree=$(insp tree)
expect_in "there is one bar, on the headless output" "$tree" "surface bar-HEADLESS-1"
expect_not_in "there is no bar for a monitor of niri" "$tree" "surface bar-DP"
expect_text "the bar shows the clock" bar-HEADLESS-1 "14:32"
expect_no_node "there are no workspace marks" bar-HEADLESS-1 ws-1

problems=$(cat "$LOG")
expect_eq "the run prints nothing to stderr" "$problems" ""

finish
