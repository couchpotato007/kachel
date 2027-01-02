#!/bin/bash
# A change from one panel to another does not close and open: the frame of the panel goes on through the change, its
# height never falls to 0, and its sides move from the control center to the calendar.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json"

insp click surface=bar-DP-1 node=#control-pill >/dev/null
insp wait >/dev/null
reply=$(insp --json record do=click surface=bar-DP-1 node=#clock-pill png=false)
expect_in "the change is recorded as a change" "$reply" '"changed":true'

frame=$(printf '%s' "$reply" | grep -oE '"id":"panel-frame".{0,600}' | head -1)
expect_in "the frame is in the course of the change" "$frame" '"w":['
heights=$(printf '%s' "$frame" | grep -oE '"h":\[[^]]*\]' | head -1)
expect_in "the frame starts at the height of the control center" "$heights" '"h":[292.0'
if printf '%s' "$heights" | grep -qE '(\[|,)0\.0(,|\])'; then
  CHECKS=$((CHECKS + 1)); FAILED+=("the frame falls to no height during the change: $heights")
else
  CHECKS=$((CHECKS + 1))
fi
widths=$(printf '%s' "$frame" | grep -oE '"w":\[[^]]*\]' | head -1)
expect_in "the sides move: the frame starts at the width of the control center" "$widths" '"w":[340.0'

finish "a change between two panels"
