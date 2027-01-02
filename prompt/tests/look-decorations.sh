#!/usr/bin/env bash
# Glow, CRT, drawn in and motion are settings of the look page: a mouse click or a key steps each one, the live look
# follows, and the values are kept in the user's file. The default look shows none of them.
source "$(dirname "$0")/lib.sh"

# No D-Bus fake: the look still opens, and the decoration stays safe without the power service.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json"
settings_call settings open look >/dev/null 2>&1
W=$(settings_window)
settle
expect_text "the glow starts at 0 percent" "$W" "0 %"
expect_no_node "the default look types no title" "$W" "frame-title-sample-0"
expect_in "the default look has no CRT" "$(insp --json state.get path=theme name=crt)" 'false'

# Mouse presses step the rows: glow (row 7) in steps of 10, CRT (row 8), motion (row 9), drawn in (row 10).
insp click surface="$W" node=#settings-rows-7 >/dev/null
insp wait >/dev/null
expect_text "a mouse click raises the glow to 10 percent" "$W" "10 %"
insp click surface="$W" node=#settings-rows-8 >/dev/null
insp wait >/dev/null
expect_in "CRT is applied to the live look" "$(insp --json state.get path=theme name=crt)" 'true'
insp click surface="$W" node=#settings-rows-10 >/dev/null
insp wait >/dev/null
expect_node "drawn in types the sample title" "$W" "frame-title-sample-0"
expect_in "the user's file keeps the glow" "$(cat "$XDG_CONFIG_HOME/kachel/settings.json")" '"glow": 10'
expect_in "the user's file keeps drawn in" "$(cat "$XDG_CONFIG_HOME/kachel/settings.json")" '"drawn": true'

# The keyboard alone: each row is reached from a window opened again (Tab moves into the settings, Down moves to a row, Enter steps it).
keyboard_step() {
  settings_call settings close >/dev/null 2>&1
  settings_call settings open look >/dev/null 2>&1
  settle
  W=$(settings_window)
  local i
  insp key surface="$W" key=Tab >/dev/null
  for i in $(seq 1 "$1"); do insp key surface="$W" key=Down >/dev/null; done
  insp key surface="$W" key=Return >/dev/null
  insp wait >/dev/null
}
keyboard_step 7
expect_in "Enter raises the glow by 10 to 20 percent" "$(cat "$XDG_CONFIG_HOME/kachel/settings.json")" '"glow": 20'
keyboard_step 8
expect_in "Enter turns the CRT off again, and the default is not kept" "$(insp --json state.get path=theme name=crt)" 'false'
keyboard_step 9
expect_text "Enter chooses the less motion" "$W" "less"
expect_in "less motion stops the drawing in of the running look" "$(insp --json state.get path=theme name=drawn)" 'false'
expect_in "the choice is part of the user's file" "$(cat "$XDG_CONFIG_HOME/kachel/settings.json")" '"motion": "less"'

# Settings window closed and opened again: the values are read from the file, and less motion types no title.
settings_call settings close >/dev/null 2>&1
settings_call settings open look >/dev/null 2>&1
settle
W=$(settings_window)
expect_no_node "less motion types no title" "$W" "frame-title-sample-0"
expect_text "the glow is still 20 percent after a restart of the page" "$W" "20 %"

finish "the look's decoration settings"
