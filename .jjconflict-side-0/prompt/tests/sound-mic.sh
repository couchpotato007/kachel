#!/usr/bin/env bash
# A program that records from the microphone shows a dot in the accent at the sign of the sound in the bar. (The dot going
# away when the recording stops is not tested here.)
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/sound-many.json"
insp wait >/dev/null
expect_node "a program records: the dot shows at the sign" bar-DP-1 sound-mic
expect_node "the sign is still there" bar-DP-1 sound-sign

finish "the microphone in use"
