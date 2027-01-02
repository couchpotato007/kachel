#!/usr/bin/env bash
# No panel writes its keys at its foot; `?` lists every key that it takes, and Escape goes back to the content.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
s1=$(stage_of DP-1)

insp click surface=bar-DP-1 node=#control-pill >/dev/null
insp wait >/dev/null
expect_no_text "the panel does not write its keys" "$s1" "Esc"
insp key surface="$s1" key=question >/dev/null
insp wait >/dev/null
expect_node "? shows the keys of the control center" "$s1" panel-keys
expect_in "? lists the hjkl keys" "$(joined_texts "$s1" panel-keys)" "move, also j k and Tab"
expect_in "? lists the switches with h l" "$(joined_texts "$s1" panel-keys)" "also h l"
expect_in "? lists Space with Enter" "$(insp find surface="$s1" type=Text)" 'text="Enter Space"'
expect_in "? lists Home and End" "$(insp find surface="$s1" type=Text)" 'text="Home End"'
insp key surface="$s1" key=Escape >/dev/null
insp wait >/dev/null
expect_no_node "the first Escape goes back out of the keys" "$s1" panel-keys

insp click surface=bar-DP-1 node=#clock-pill >/dev/null
insp wait >/dev/null
expect_no_text "the panel does not write its keys" "$s1" "Esc"
insp key surface="$s1" key=question >/dev/null
insp wait >/dev/null
expect_in "? lists the calendar's month keys with hl" "$(joined_texts "$s1" panel-keys)" "the month, also h l"
expect_in "? lists the click on the title" "$(joined_texts "$s1" panel-keys)" "or a click on the title"
expect_in "? lists Enter with back to today" "$(joined_texts "$s1" panel-keys)" "back to today"

finish "? lists every key of a panel"
