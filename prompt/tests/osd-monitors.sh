#!/usr/bin/env bash
# Two monitors: the card shows on the monitor that has the focus, and only there, once the focus has moved to the other one.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-focus.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/audio.json"

insp clock.advance by=500 >/dev/null  # the fake moves the focus to workspace 4, on DP-2
kachel call --socket "$SOCK" volume up >/dev/null 2>&1
expect_in "the card is on the monitor that has the focus" "$(card_of DP-2)" "panel-"
expect_eq "no card is on the monitor without the focus" "$(card_of DP-1)" ""
expect_eq "one card, not one for each monitor" "$(cards_shown DP-1 DP-2)" "1"

finish
