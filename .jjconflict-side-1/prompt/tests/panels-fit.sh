#!/usr/bin/env bash
# The content of a panel fills its inner width: the tiles, the slider and the list end at the same right edge, every
# text lies a padding inside the frame, the title stands in the middle of its line, and the text of a panel is in the font of the shell (the stage
# is a surface of its own).
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/control-dbus.json" \
  --fake audio="$FAKES/audio.json" --fake brightness="$FAKES/control-brightness.json" --fake nightlight="$FAKES/control-nightlight.json"
s1=$(stage_of DP-1)

right_of() { awk '{ print $1 + $3 }' <<< "$1"; }

insp click surface=bar-DP-1 node=#control-pill >/dev/null
insp wait >/dev/null
frame=$(bounds_of "$s1" panel-frame)
inner=$(awk '{ print $1 + $3 - 14 }' <<< "$frame")
expect_num "the second tile of a row ends at the inner right edge of the frame" "$(right_of "$(bounds_of "$s1" tile-keep-awake)")" "$inner"
expect_num "the slider ends at the inner right edge of the frame" "$(right_of "$(bounds_of "$s1" control-volume)")" "$inner"
expect_num "the list ends at the inner right edge of the frame" "$(right_of "$(bounds_of "$s1" control-profiles)")" "$inner"
expect_in "the text of the control center is in the font of the shell" "$(insp --json tree surface="$s1")" '"font":"Cascadia Mono"'

# The control center hangs at the right edge of the screen: its shape is drawn past the edge, so that it has no line, no
# corner and no strip of the desktop there, and the edge itself is joined as the bar is.
shape_right() { insp --json tree surface="$s1" | grep -oE '"x1":[0-9.]+' | head -1 | cut -d: -f2; }
expect_eq "a panel at the edge of the screen is drawn past it" "$(awk -v x="$(shape_right)" 'BEGIN { print (x > 1920 ? "yes" : "no") }')" "yes"

outside() { texts_outside "$s1" 14; }
expect_num "the title of the control center is in the middle of the line of its frame" "$(title_off "$s1" control)" "0"
expect_eq "no text of the control center is outside its frame" "$(outside)" "0"
insp key surface="$s1" key=question >/dev/null; insp wait >/dev/null
expect_eq "no text of the keys of the control center is outside its frame" "$(outside)" "0"
expect_eq "no text of the keys of the control center is cut" "$(insp --json tree surface="$s1" | grep -o '"ellipsis":true' | wc -l | tr -d ' ')" "0"
insp key surface="$s1" key=Escape >/dev/null; insp wait >/dev/null

insp click surface=bar-DP-1 node=#clock-pill >/dev/null
insp wait >/dev/null
frame=$(bounds_of "$s1" panel-frame)
expect_num "the days fill the inner width of the calendar" \
  "$(right_of "$(bounds_of "$s1" calendar-grid)")" "$(awk '{ print $1 + $3 - 14 }' <<< "$frame")"

expect_num "the title of the calendar is in the middle of the line of its frame" "$(title_off "$s1" calendar)" "0"
expect_eq "no text of the calendar is outside its frame" "$(outside)" "0"
insp key surface="$s1" key=question >/dev/null; insp wait >/dev/null
expect_text "the keys of the calendar are shown" "$s1" "keys"
expect_text "the description of the week is shown word by word" "$s1" "also "
expect_eq "no text of the keys is outside the frame" "$(outside)" "0"
expect_eq "no text of the keys is cut" "$(insp --json tree surface="$s1" | grep -o '"ellipsis":true' | wc -l | tr -d ' ')" "0"

finish "the content fills the width of its panel, and the title stands in its line"
