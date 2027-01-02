#!/bin/bash
# The volume on the short display: a change of the default output shows its card on the focused monitor, with the track
# and the percentage; quick changes keep one card that shows the latest value; a mute shows the word muted, and the card
# comes back after it has left. The calls `volume up`, `down` and `mute` ask PipeWire for the change.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/audio.json"

# card_surface: the name of the card's surface (panel-N), which is counted up when a card opens again.
card_surface() { insp tree | grep -o 'surface panel-[0-9]*' | head -1 | sed 's/surface //'; }

expect_not_in "nothing shows at the start of the shell" "$(insp tree)" "surface panel"

kachel call --socket "$SOCK" volume up >/dev/null 2>&1
expect_status "volume up answers" "$?" "0"
expect_eq "the call sets the volume of the default output by 5 %" "$(fake_log audio AudioVolume)" '{"AudioVolume":{"id":40,"volume":0.45}}'
expect_in "the card is shown" "$(insp tree)" "surface panel-1"
expect_text "the card shows the new level" panel-1 "45%"
expect_text "the card is titled sound" panel-1 "sound"
expect_in "the card is on the focused monitor" "$(insp --json tree surface=panel-1)" '"output":"DP-1"'

kachel call --socket "$SOCK" volume up >/dev/null 2>&1
kachel call --socket "$SOCK" volume up >/dev/null 2>&1
expect_text "two more steps show the latest level" panel-1 "55%"
expect_eq "quick changes keep one card" "$(insp tree | grep -c '^surface panel')" "1"

kachel call --socket "$SOCK" volume mute >/dev/null 2>&1
expect_status "volume mute answers" "$?" "0"
expect_in "the mute is logged" "$(fake_log audio AudioMute)" '{"AudioMute":{"id":40,"muted":true}}'
expect_text "a mute shows the word muted" panel-1 "muted"
expect_no_text "the percentage is not shown while muted" panel-1 "55%"

# The card leaves 1.5 s after the last change; a change after that opens a card again.
insp clock.advance by=1600 >/dev/null
insp clock.advance settle=true >/dev/null
expect_not_in "the card has left" "$(insp tree)" "surface panel"

kachel call --socket "$SOCK" volume mute >/dev/null 2>&1
expect_in "the unmute is logged" "$(fake_log audio AudioMute)" '{"AudioMute":{"id":40,"muted":false}}'
card=$(card_surface)
expect_eq "a card opens again, with the level that was kept" "$card" "panel-2"
expect_text "the card shows the level that was kept" "$card" "55%"

kachel call --socket "$SOCK" volume down >/dev/null 2>&1
expect_in "volume down steps from the level kept" "$(fake_log audio AudioVolume)" '{"AudioVolume":{"id":40,"volume":0.5}}'
expect_text "the card shows the level after a step down" "$(card_surface)" "50%"

finish
