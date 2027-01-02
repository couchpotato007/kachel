#!/usr/bin/env bash
# The calls of the sound: `kachel call sound output NAME` chooses the output named NAME, and an unknown name is an error that
# names it; `kachel call sound open` opens the sound panel on the monitor with the focus.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/sound-one.json"
insp wait >/dev/null

settings_call sound output headset >/dev/null; settle
expect_in "the call chooses the output by its name" "$(fake_log audio)" '"AudioDefault":{"id":41}'

out=$(settings_call sound output nope 2>&1); status=$?
expect_status "an unknown output is refused" "$status" "1"
expect_in "the refusal names the output" "$out" "there is no output nope"

settings_call sound open >/dev/null; settle
s1=$(stage_of DP-1)
expect_node "the call opens the sound panel" "$s1" sound-out

finish "the calls of the sound"
