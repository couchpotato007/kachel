#!/usr/bin/env bash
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
# The frame has its foot under its content (10 px), so the control center's tiles and its settings make 130 px.
expect_in "the frame starts at the height of the control center, which has its two tiles here" "$heights" '"h":[130.0'
if printf '%s' "$heights" | grep -qE '(\[|,)0\.0(,|\])'; then
  CHECKS=$((CHECKS + 1)); FAILED+=("the frame falls to no height during the change: $heights")
else
  CHECKS=$((CHECKS + 1))
fi
widths=$(printf '%s' "$frame" | grep -oE '"w":\[[^]]*\]' | head -1)
expect_in "the sides move: the frame starts at the width of the control center" "$widths" '"w":[340.0'

# The old content fades while it leaves: 50 ms after the change it is still there, and it is gone by 300 ms. The lines of
# the new content rise after it: the first row of the control center is not yet visible at 50 ms. The change goes back to
# the control center here.
rec=$(insp --json record do=click surface=bar-DP-1 node=#control-pill frames=25 for=400ms png=false)
old=$(course_of "$rec" calendar-content)
new=$(course_of "$rec" tile-flight)
expect_in "the old content is in the course" "$old" '"to":'
old_op=$(values_of "$old" opacity)
expect_in "50 ms after the change the old content is still there" \
  "$(awk -v v="$(value_at "$old_op" 3)" 'BEGIN { print (v > 0.1 ? "yes" : "no") }')" "yes"
expect_in "the old content is gone by 300 ms" \
  "$(awk -v t="$(printf '%s' "$old" | grep -oE '"to":[0-9]+' | grep -oE '[0-9]+')" 'BEGIN { print (t < 300 ? "yes" : "no") }')" "yes"
expect_in "the new content has not risen at 50 ms" \
  "$(awk -v v="$(value_at "$(values_of "$new" opacity)" 3)" 'BEGIN { print (v < 0.01 ? "yes" : "no") }')" "yes"

finish "a change between two panels"
