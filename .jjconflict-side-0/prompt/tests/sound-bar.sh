#!/usr/bin/env bash
# The sound module in the bar: a sign with its steps, which the wheel over it changes by 5 %, and a middle press mutes
# the output. A click opens the sound panel. A change by the wheel shows no OSD. Without an output there is no module.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/sound-one.json"
insp wait >/dev/null

expect_node "the sound module is in the bar" bar-DP-1 sound-pill
expect_node "the sign has its steps" bar-DP-1 sound-sign
expect_no_node "no program records: no dot at the sign" bar-DP-1 sound-mic

insp scroll surface=bar-DP-1 node=#sound-pill dy=-48 >/dev/null; settle
expect_num "the wheel up raises the output by 5 %" "$(fake_log audio AudioVolume | tail -1 | grep -o '"volume":[0-9.]*' | cut -d: -f2)" 0.45
expect_eq "the wheel shows no OSD" "$(cards_shown DP-1)" "0"

insp click surface=bar-DP-1 node=#sound-pill button=middle >/dev/null; settle
expect_in "a middle press mutes the output" "$(fake_log audio AudioMute)" '"muted":true'

insp click surface=bar-DP-1 node=#sound-pill >/dev/null; settle
expect_node "a click opens the sound panel" "$(stage_of DP-1)" sound-out

finish "the sound module in the bar"
