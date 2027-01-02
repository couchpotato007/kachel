#!/usr/bin/env bash
# Without a microphone the panel shows the output only: no section of the microphone and no empty box. A name of 60
# characters in the list of the outputs is cut with an ellipsis. The panel opens by keyboard alone, from the call, and Enter
# chooses the row that has the focus.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/sound-nomic.json"
insp wait >/dev/null
settings_call sound open >/dev/null; settle
s1=$(stage_of DP-1)

expect_node "the output is in the panel" "$s1" sound-out
expect_no_node "without a microphone there is no section of it" "$s1" sound-mic
expect_no_text "without a microphone there is no microphone readout" "$s1" "microphone"
expect_node "the output's list is there" "$s1" sound-out-list
expect_eq "the long name is cut with an ellipsis" "$(node_chunk "$s1" sound-out-list-0-name | grep -c '"ellipsis":true')" "1"

insp key surface="$s1" key=Down >/dev/null; settle
insp key surface="$s1" key=Return >/dev/null; settle
expect_in "Enter chooses the row of the focus" "$(fake_log audio)" '"AudioDefault":{"id":41}'

finish "the sound panel without a microphone, with a long name"
