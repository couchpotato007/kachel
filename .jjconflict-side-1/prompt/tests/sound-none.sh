#!/usr/bin/env bash
# Without an output (PipeWire has no device) the sound module is not in the bar: no empty box and no error; the call that
# opens the panel is refused in words.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/sound-none.json"
insp wait >/dev/null

expect_no_node "no output, no sound module" bar-DP-1 sound-pill
expect_node "the other modules stay" bar-DP-1 clock-pill

out=$(settings_call sound open 2>&1); status=$?
expect_status "without an output the call is refused" "$status" "1"
expect_in "the refusal says there is no output" "$out" "there is no output to show"
expect_no_node "and no panel opens" bar-DP-1 sound-out

finish "no output, no sound module"
