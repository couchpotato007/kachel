#!/bin/bash
# Two monitors: the card shows on the monitor that has the focus, and only there, once the focus has moved to the other one.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-focus.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/audio.json"

insp clock.advance by=500 >/dev/null  # the fake moves the focus to workspace 4, on DP-2
kachel call --socket "$SOCK" volume up >/dev/null 2>&1
expect_in "the card is on the monitor that has the focus" "$(insp --json tree surface=panel-1)" '"output":"DP-2"'
expect_eq "one card, not one for each monitor" "$(insp tree | grep -c '^surface panel')" "1"

finish
