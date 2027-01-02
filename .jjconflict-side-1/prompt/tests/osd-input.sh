#!/usr/bin/env bash
# The card takes no input: it is click-through and takes no keyboard. A click on it reaches nothing, and a key is not handled.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/audio.json"

kachel call --socket "$SOCK" volume up >/dev/null 2>&1
card=$(card_of DP-1)
props=$(insp --json tree surface="$card")
expect_in "the card is click-through" "$props" '"click_through":true'
expect_in "the card takes no keyboard" "$props" '"keyboard":"Never"'

expect_in "a click on the card reaches nothing" "$(insp click surface="$card" x=150 y=40)" "clicked nothing"
expect_in "a key is not handled by the card" "$(insp key surface="$card" key=Escape)" '"handled_by":null'
expect_in "the card is still there after the click and the key" "$(card_of DP-1)" "panel-"

finish
