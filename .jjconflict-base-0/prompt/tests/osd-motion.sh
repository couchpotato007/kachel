#!/usr/bin/env bash
# The card glides in and out: its opacity and its scale run while it appears, the track glides at a new value, and
# nothing is animated once it has left.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/audio.json"

kachel call --socket "$SOCK" volume up >/dev/null 2>&1
card=$(card_of DP-1)
moving=$(insp --json tree surface="$card")
expect_in "the card fades in" "$moving" '"property":"opacity"'
expect_in "the card scales in with a spring" "$moving" '"property":"scale"'

insp clock.advance settle=true >/dev/null
expect_not_in "nothing moves once the card is at rest" "$(insp --json tree surface="$card")" '"animations"'

insp clock.advance by=1600 >/dev/null
insp clock.advance settle=true >/dev/null
expect_not_in "nothing moves once the card has left" "$(insp --json tree surface=bar-DP-1)" '"animations"'

finish
