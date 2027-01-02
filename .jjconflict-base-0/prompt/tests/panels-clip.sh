#!/usr/bin/env bash
# Nothing of a panel is painted outside its frame while it opens: its content is clipped to the frame at 100 ms, and the
# clipping box lies in the frame.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"

rec=$(insp --json record do=click surface=bar-DP-1 node=#control-pill frames=25 for=400ms png=false)
frame=$(course_of "$rec" panel-frame)
body=$(course_of "$rec" panel-body)
expect_in "the frame is in the course" "$frame" '"w":'
expect_in "the clipping box is in the course" "$body" '"w":'
i=6  # 96 ms of 400 ms, in 16 ms frames
fx=$(value_at "$(values_of "$frame" x)" $i)
fw=$(value_at "$(values_of "$frame" w)" $i)
bx=$(value_at "$(values_of "$body" x)" $i)
bw=$(value_at "$(values_of "$body" w)" $i)
expect_in "at 96 ms the frame is opening, not yet at its width" "$(awk -v f="$fw" 'BEGIN { print (f < 340 ? "yes" : "no") }')" "yes"
expect_in "the clipping box is inside the frame on the left" "$(awk -v a="$bx" -v b="$fx" 'BEGIN { print (a >= b - 0.01 ? "yes" : "no") }')" "yes"
expect_in "the clipping box is inside the frame on the right" \
  "$(awk -v a="$bx" -v w="$bw" -v b="$fx" -v c="$fw" 'BEGIN { print (a + w <= b + c + 0.01 ? "yes" : "no") }')" "yes"
expect_in "the content is cut at the clipping box, which is narrower than the content" \
  "$(awk -v w="$bw" 'BEGIN { print (w < 312 ? "yes" : "no") }')" "yes"

finish "nothing of a panel is painted outside its frame at 96 ms of an opening"
