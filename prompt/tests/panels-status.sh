#!/usr/bin/env bash
# The status line of each panel names its keys and `?`, and `?` lists every key the panel takes: the ones that the status
# line leaves out too (hjkl, Space and Home and End in the control center; the day keys, Enter and Home and End in the
# calendar).
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
s1=$(stage_of DP-1)

insp click surface=bar-DP-1 node=#control-pill >/dev/null
insp wait >/dev/null
expect_text "the control center's status line shows Up Down" "$s1" "Up Down"
expect_text "the status line says what Enter does" "$s1" "press"
expect_text "the status line says what Esc does" "$s1" "close"
expect_text "the status line names ?" "$s1" "?"
insp key surface="$s1" key=question >/dev/null
insp wait >/dev/null
expect_node "? shows the keys of the control center" "$s1" panel-keys
expect_in "? lists the hjkl keys" "$(insp find surface="$s1" type=Text)" 'text="move, also j k and Tab"'
expect_in "? lists the switches with h l" "$(insp find surface="$s1" type=Text)" "also h l"
expect_in "? lists Space with Enter" "$(insp find surface="$s1" type=Text)" 'text="Enter Space"'
expect_in "? lists Home and End" "$(insp find surface="$s1" type=Text)" 'text="Home End"'
insp key surface="$s1" key=Escape >/dev/null
insp wait >/dev/null
expect_no_node "the first Escape goes back out of the keys" "$s1" panel-keys

insp click surface=bar-DP-1 node=#clock-pill >/dev/null
insp wait >/dev/null
expect_text "the calendar's status line shows the day keys" "$s1" "day"
expect_text "the calendar's status line shows the week keys" "$s1" "week"
expect_text "the calendar's status line says what Esc does" "$s1" "close"
expect_text "the calendar's status line names ?" "$s1" "?"
insp key surface="$s1" key=question >/dev/null
insp wait >/dev/null
expect_in "? lists the calendar's day keys with hl" "$(insp find surface="$s1" type=Text)" 'text="the day, also h l"'
expect_in "? lists the first and the last day" "$(insp find surface="$s1" type=Text)" 'text="Home End"'
expect_in "? lists Enter with back to today" "$(insp find surface="$s1" type=Text)" 'text="back to today"'

finish "the status line of each panel, and ? lists every key"
