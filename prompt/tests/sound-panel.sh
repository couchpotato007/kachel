#!/usr/bin/env bash
# The sound panel: the output with its slider and its list of outputs, and the microphone with its slider; a list of one
# device is left out. A press on a row chooses that device. By keyboard, the arrows move the focus, Left and Right change
# the slider that has it, and Enter chooses the row.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/sound-one.json"
insp wait >/dev/null
insp click surface=bar-DP-1 node=#sound-pill >/dev/null; settle
s1=$(stage_of DP-1)

expect_text "the output reads its percent" "$s1" "40 %"
expect_text "the microphone reads its percent" "$s1" "80 %"
expect_node "the list of the outputs is there" "$s1" sound-out-list
expect_no_node "the list of the microphones is left out: one device" "$s1" sound-mic-list

press() { insp key surface="$s1" key="$1" >/dev/null; settle; }

# The focus starts on the output's slider: Right raises it by 5 %.
press Right
expect_in "Right raises the output by 5 %" "$(fake_log audio)" '"AudioVolume":{"id":40,"volume":0.45}'

# Down moves to the first row: Headset, then Enter chooses it (the outputs are sorted by title).
press Down
press Return
expect_in "Enter chooses the row of the focus" "$(fake_log audio)" '"AudioDefault":{"id":41}'

# The microphone's slider is the last item: two Down moves reach it, and Right raises its volume.
press Down
press Down
press Right
expect_in "Right raises the microphone by 5 %" "$(fake_log audio)" '"AudioVolume":{"id":50,"volume":0.85'

insp click surface="$s1" node=#sound-out-list-0 >/dev/null; settle
expect_in "a press on a row chooses that output" "$(fake_log audio)" '"AudioDefault":{"id":41}'

finish "the sound panel by keyboard and by mouse"
