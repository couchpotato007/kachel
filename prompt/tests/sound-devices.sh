#!/usr/bin/env bash
# The devices follow PipeWire: a device that comes is listed, and one that goes leaves its row; the shell chooses no
# device by itself. With one output left the list of the outputs is left out. The fake's events come on the fake clock,
# which the test advances.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/sound-events.json"
insp wait >/dev/null
insp click surface=bar-DP-1 node=#sound-pill >/dev/null; settle
s1=$(stage_of DP-1)
expect_text "the headset is listed before the change" "$s1" "Headset"

insp clock.advance by=4500 >/dev/null; settle
expect_text "a device that comes is listed" "$s1" "Dock"
expect_no_text "a device that goes leaves its row" "$s1" "Headset"
expect_eq "the shell chooses no device by itself" "$(fake_log audio AudioDefault | wc -l | tr -d ' ')" "0"

insp clock.advance by=4000 >/dev/null; settle
expect_no_node "with one output left the list is left out" "$s1" sound-out-list
expect_text "the output that is left reads its percent" "$s1" "40 %"

finish "the devices follow the service"
