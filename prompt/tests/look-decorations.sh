#!/usr/bin/env bash
# Glow, CRT, drawn in and motion are settings of the look page: a mouse click or a key steps each one, the live look
# follows, and the values are kept in the user's file. The default look shows none of them.
source "$(dirname "$0")/lib.sh"

# slide_to NODE FRACTION: presses the pointer on the track of a slider (a drag that starts and ends there), at the given
# fraction of its width, as a mouse does. A click by the inspector is a press for a pick, which a level does not use.
slide_to() {
  local x y w h px py
  read -r x y w h <<< "$(bounds_of "$W" "$1")"
  px=$(awk -v x="$x" -v w="$w" -v f="$2" 'BEGIN { printf "%d", x + w * f }')
  py=$(awk -v y="$y" -v h="$h" 'BEGIN { printf "%d", y + h / 2 }')
  insp pointer surface="$W" x="$px" y="$py" action=move >/dev/null; insp wait >/dev/null
  insp pointer surface="$W" x="$px" y="$py" action=down >/dev/null; insp wait >/dev/null
  insp pointer surface="$W" x="$((px + 8))" y="$py" action=move >/dev/null; insp wait >/dev/null
  insp pointer surface="$W" x="$px" y="$py" action=move >/dev/null; insp wait >/dev/null
  insp pointer surface="$W" x="$px" y="$py" action=up >/dev/null; insp wait >/dev/null
}

# No D-Bus fake: the look still opens, and the decoration stays safe without the power service.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json"
settings_call settings open look >/dev/null 2>&1
W=$(settings_window)
settle
expect_text "the glow starts at 0 percent" "$W" "0 %"
expect_no_node "the default look types no title" "$W" "frame-title-sample-0"
expect_eq "the default look has no CRT" "$(value_of theme crt)" 'false'

# Mouse: a click on the slider of the glow (row 7, a level in steps of 10) sets it to the place of the click; a click on a
# switch row turns it (CRT, row 8, and drawn in, row 10); motion (row 9) is a choice and opens its dropdown.
slide_to look.glow-level 0.5
expect_text "a press on the glow slider sets the glow to 50 percent" "$W" "50 %"
insp click surface="$W" node=#settings-rows-8 >/dev/null
insp wait >/dev/null
expect_eq "CRT is applied to the live look" "$(value_of theme crt)" 'true'
insp click surface="$W" node=#settings-rows-10 >/dev/null
insp wait >/dev/null
expect_node "drawn in types the sample title" "$W" "frame-title-sample-0"
expect_in "the user's file keeps the glow" "$(cat "$XDG_CONFIG_HOME/kachel/settings.json")" '"glow": 50'
expect_in "the user's file keeps drawn in" "$(cat "$XDG_CONFIG_HOME/kachel/settings.json")" '"drawn": true'

# The keyboard alone: each row is reached from a window opened again (Return enters the page, Down moves to a row). Right
# steps a level, Enter turns a switch, and a choice opens its dropdown, where Down and Enter choose.
keyboard_step() {
  settings_call settings close >/dev/null 2>&1
  settings_call settings open look >/dev/null 2>&1
  settle
  W=$(settings_window)
  local i
  insp key surface="$W" key=Return >/dev/null
  for i in $(seq 1 "$1"); do insp key surface="$W" key=Down >/dev/null; done
  insp wait >/dev/null
}
keyboard_step 7
insp key surface="$W" key=Right >/dev/null; insp wait >/dev/null
expect_in "Right raises the glow by 10 to 60 percent" "$(cat "$XDG_CONFIG_HOME/kachel/settings.json")" '"glow": 60'
keyboard_step 8
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
expect_eq "Enter turns the CRT off again, and the default is not kept" "$(value_of theme crt)" 'false'
keyboard_step 9
P=$(insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"')
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
P=$(insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"')
insp key surface="$P" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$P" key=Return >/dev/null; insp wait >/dev/null
expect_text "the dropdown chooses the less motion" "$W" "less"
expect_eq "less motion stops the drawing in of the running look" "$(value_of theme drawn)" 'false'
expect_in "the choice is part of the user's file" "$(cat "$XDG_CONFIG_HOME/kachel/settings.json")" '"motion": "less"'

# Settings window closed and opened again: the values are read from the file, and less motion types no title.
settings_call settings close >/dev/null 2>&1
settings_call settings open look >/dev/null 2>&1
settle
W=$(settings_window)
expect_no_node "less motion types no title" "$W" "frame-title-sample-0"
expect_text "the glow is still 60 percent after a restart of the page" "$W" "60 %"

finish "the look's decoration settings"
