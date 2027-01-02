#!/usr/bin/env bash
# The content of a panel fills its inner width: the tiles, the slider and the list end at the same right edge, the frame
# ends one padding and the band of the title under its status line, and the text of a panel is in the font of the shell (the stage
# is a surface of its own).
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
expect_num "the second tile of a row ends at the inner right edge of the frame" "$(right_of "$(bounds_of "$s1" tile-keep-awake)")" "$inner"
expect_num "the slider ends at the inner right edge of the frame" "$(right_of "$(bounds_of "$s1" control-volume)")" "$inner"
expect_num "the list ends at the inner right edge of the frame" "$(right_of "$(bounds_of "$s1" control-profiles)")" "$inner"
expect_num "the frame ends a padding and the title band under the status line" \
  "$(awk -v f="$(bottom_of "$frame")" -v s="$(bottom_of "$(bounds_of "$s1" status)")" 'BEGIN { printf "%.2f", f - s }')" "38.00"
expect_in "the status line ends inside the frame" \
  "$(awk -v s="$(right_of "$(bounds_of "$s1" status)")" -v f="$inner" 'BEGIN { print (s <= f + 0.01 ? "yes" : "no") }')" "yes"
expect_in "the text of the control center is in the font of the shell" "$(insp --json tree surface="$s1")" '"font":"Cascadia Mono"'

# Inside the frame: a text of the panel lies one padding in from the frame's edges, the title at the bottom left too. `outside`
# counts the texts of the stage that do not; `inside` tells whether the node with this id does.
outside() {
  insp tree surface="$s1" | awk -v f="$(bounds_of "$s1" panel-frame)" '
    BEGIN { split(f, b, " ") }
    /Text \[/ {
      s = $0; sub(/.*\[/, "", s); sub(/\].*/, "", s); gsub(/[,x]/, " ", s); split(s, a, " ")
      if (a[1] < b[1] + 14 - 0.01 || a[2] < b[2] + 14 - 0.01 || a[1] + a[3] > b[1] + b[3] - 14 + 0.01 || a[2] + a[4] > b[2] + b[4] - 14 + 0.01) n++
    }
    END { print n + 0 }'
}
inside() {
  awk -v t="$(bounds_of "$s1" "$1")" -v f="$(bounds_of "$s1" panel-frame)" 'BEGIN {
    split(t, a, " "); split(f, b, " ")
    print (a[3] > 0 && a[1] >= b[1] + 14 - 0.01 && a[2] >= b[2] + 14 - 0.01 && a[1] + a[3] <= b[1] + b[3] - 14 + 0.01 && a[2] + a[4] <= b[2] + b[4] - 14 + 0.01 ? "yes" : "no") }'
}
expect_eq "the title of the control center is inside its frame" "$(inside panel-title-control)" "yes"
expect_eq "no text of the control center is outside its frame" "$(outside)" "0"
insp key surface="$s1" key=question >/dev/null; insp wait >/dev/null
expect_eq "no text of the keys of the control center is outside its frame" "$(outside)" "0"
expect_eq "no text of the keys of the control center is cut" "$(insp --json tree surface="$s1" | grep -o '"ellipsis":true' | wc -l | tr -d ' ')" "0"
insp key surface="$s1" key=Escape >/dev/null; insp wait >/dev/null

insp click surface=bar-DP-1 node=#clock-pill >/dev/null
insp wait >/dev/null
frame=$(bounds_of "$s1" panel-frame)
expect_num "the calendar's frame ends a padding and the title band under its status line" \
  "$(awk -v f="$(bottom_of "$frame")" -v s="$(bottom_of "$(bounds_of "$s1" status)")" 'BEGIN { printf "%.2f", f - s }')" "38.00"
expect_in "the status line of the calendar ends inside the frame" \
  "$(awk -v s="$(right_of "$(bounds_of "$s1" status)")" -v f="$(awk '{ print $1 + $3 - 14 }' <<< "$frame")" 'BEGIN { print (s <= f + 0.01 ? "yes" : "no") }')" "yes"
expect_num "the days fill the inner width of the calendar" \
  "$(right_of "$(bounds_of "$s1" calendar-grid)")" "$(awk '{ print $1 + $3 - 14 }' <<< "$frame")"

expect_eq "the title of the calendar is inside its frame" "$(inside panel-title-calendar)" "yes"
expect_eq "no text of the calendar is outside its frame" "$(outside)" "0"
insp key surface="$s1" key=question >/dev/null; insp wait >/dev/null
expect_text "the keys of the calendar are shown" "$s1" "keys"
expect_text "the description of the week is shown word by word" "$s1" "also "
expect_eq "no text of the keys is outside the frame" "$(outside)" "0"
expect_eq "no text of the keys is cut" "$(insp --json tree surface="$s1" | grep -o '"ellipsis":true' | wc -l | tr -d ' ')" "0"

finish "the content fills the width of its panel, and the frame ends under the status line"
