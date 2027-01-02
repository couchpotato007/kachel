#!/usr/bin/env bash
# The content of a panel fills its inner width: the tiles, the slider and the list end at the same right edge, the frame
# ends one padding under its status line, and the text of a panel is in the font of the shell (the stage is a surface of its own).
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/control-dbus.json" \
  --fake audio="$FAKES/audio.json" --fake brightness="$FAKES/control-brightness.json" --fake nightlight="$FAKES/control-nightlight.json"
s1=$(stage_of DP-1)

right_of() { awk '{ print $1 + $3 }' <<< "$1"; }
bottom_of() { awk '{ print $2 + $4 }' <<< "$1"; }

insp click surface=bar-DP-1 node=#control-pill >/dev/null
insp wait >/dev/null
frame=$(bounds_of "$s1" panel-frame)
inner=$(awk '{ print $1 + $3 - 14 }' <<< "$frame")
expect_num "the second tile ends at the inner right edge of the frame" "$(right_of "$(bounds_of "$s1" tile-do-not-disturb)")" "$inner"
expect_num "the slider ends at the inner right edge of the frame" "$(right_of "$(bounds_of "$s1" control-volume)")" "$inner"
expect_num "the list ends at the inner right edge of the frame" "$(right_of "$(bounds_of "$s1" control-profiles)")" "$inner"
expect_num "the frame ends one padding under the status line" \
  "$(awk -v f="$(bottom_of "$frame")" -v s="$(bottom_of "$(bounds_of "$s1" status)")" 'BEGIN { printf "%.2f", f - s }')" "14.00"
expect_in "the status line ends inside the frame" \
  "$(awk -v s="$(right_of "$(bounds_of "$s1" status)")" -v f="$inner" 'BEGIN { print (s <= f + 0.01 ? "yes" : "no") }')" "yes"
expect_in "the text of the control center is in the font of the shell" "$(insp --json tree surface="$s1")" '"font":"Cascadia Mono"'

insp click surface=bar-DP-1 node=#clock-pill >/dev/null
insp wait >/dev/null
frame=$(bounds_of "$s1" panel-frame)
expect_num "the calendar's frame ends one padding under its status line" \
  "$(awk -v f="$(bottom_of "$frame")" -v s="$(bottom_of "$(bounds_of "$s1" status)")" 'BEGIN { printf "%.2f", f - s }')" "14.00"
expect_in "the status line of the calendar ends inside the frame" \
  "$(awk -v s="$(right_of "$(bounds_of "$s1" status)")" -v f="$(awk '{ print $1 + $3 - 14 }' <<< "$frame")" 'BEGIN { print (s <= f + 0.01 ? "yes" : "no") }')" "yes"
expect_num "the days fill the inner width of the calendar" \
  "$(right_of "$(bounds_of "$s1" calendar-grid)")" "$(awk '{ print $1 + $3 - 14 }' <<< "$frame")"

finish "the content fills the width of its panel, and the frame ends under the status line"
