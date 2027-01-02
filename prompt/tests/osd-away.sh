#!/bin/bash
# PipeWire goes away and comes back with the volume it had: neither the going nor the coming back is a change, and the next
# change after it is shown.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/audio-away.json"

insp clock.advance by=1000 >/dev/null  # PipeWire goes away
expect_not_in "going away shows nothing" "$(insp tree)" "surface panel"
insp clock.advance by=1000 >/dev/null  # and comes back with the same volume
expect_not_in "coming back shows nothing" "$(insp tree)" "surface panel"

kachel call --socket "$SOCK" volume up >/dev/null 2>&1
expect_text "the next change after it is shown" panel-1 "45%"

finish
