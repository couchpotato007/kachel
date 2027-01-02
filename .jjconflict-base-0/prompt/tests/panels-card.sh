#!/usr/bin/env bash
# The short display comes while a panel is open: a change of the volume shows its card, and the panel stays open with its
# content, and the card goes away on its own 1.5 s after the change.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/audio.json"
s1=$(stage_of DP-1)

insp click surface=bar-DP-1 node=#control-pill >/dev/null
insp wait >/dev/null
expect_node "the control center is open" "$s1" tile-do-not-disturb

kachel call --socket "$SOCK" volume up >/dev/null 2>&1
expect_in "the card shows while the panel is open" "$(card_of DP-1)" "panel-"
expect_text "the card shows the new level" "$(card_of DP-1)" "45%"
expect_node "the panel stays open" "$s1" tile-do-not-disturb
expect_in "the panel's frame is still there" "$(insp --json find surface="$s1" id=panel-frame)" '"matches":[{'

insp clock.advance by=1600 >/dev/null
insp clock.advance settle=true >/dev/null
expect_eq "the card has left 1.5 s after the change" "$(card_of DP-1)" ""
expect_node "and the panel is still open" "$s1" tile-do-not-disturb

finish "the card shows while a panel is open, and the panel stays open"
