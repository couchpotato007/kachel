#!/usr/bin/env bash
# The questions of the session menu: log out, restart and power off ask first, with the focus on "cancel" and the number of
# open windows in the question. Lock and suspend do not ask. Enter on cancel or Escape goes back to the rows; the right
# button runs the action only when it is chosen.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-seven.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/session.json"

insp call target=session name=toggle >/dev/null
settle
m=$(surface_of session-menu)
key() { insp key surface="$m" key="$@" >/dev/null; }
question() { insp --json find surface="$m" id=session-question | grep -oE '"text":"[^"]*"' | head -1; }
asked() { insp --json state.get path=session | grep -oE '"asking":[^,}]*' | head -1; }

key r
key Return
settle
expect_in "restart asks with the windows that are open" "$(question)" "restart? 7 windows are open"
expect_in "the question has the focus on cancel" "$(insp --json state.get path=session)" '"answer":0'
expect_text "cancel is a button" "$m" "cancel"
expect_text "restart is the other button" "$m" "restart"
expect_eq "nothing is run before the answer" "$(grep -c '"method":"Reboot"' "$FAKE_LOG")" "0"

key Return
settle
expect_eq "Enter on cancel goes back to the rows" "$(surface_of session-menu)" "$m"
expect_eq "the rows are back, and no restart ran" "$(grep -c '"method":"Reboot"' "$FAKE_LOG")" "0"
expect_text "the rows are back" "$m" "power off"

key r
key Return
settle
key Right
expect_in "Right moves the focus to restart" "$(insp --json state.get path=session)" '"answer":1'
key Return
settle
expect_in "restart, once chosen, asks logind to reboot" "$(cat "$FAKE_LOG")" '"method":"Reboot"'
expect_eq "and the menu closes" "$(surface_of session-menu)" ""

insp call target=session name=toggle >/dev/null
settle
m=$(surface_of session-menu)
key p
key Return
settle
expect_in "power off asks, with one word for a count of one" "$(question)" "power off? 7 windows are open"
key Escape
settle
expect_text "Escape leaves the question for the rows" "$m" "power off"
expect_no_text "the question is gone" "$m" "power off? 7 windows are open"
expect_eq "and nothing is powered off" "$(grep -c '"method":"PowerOff"' "$FAKE_LOG")" "0"

key l
key Return
settle
expect_in "lock does not ask: it starts the lock program" "$(cat "$FAKE_LOG")" '"Spawn":{"command":["kachel","lock","--","lock"]}'

insp call target=session name=toggle >/dev/null
settle
m=$(surface_of session-menu)
key o
key Return
settle
expect_in "log out asks" "$(question)" "log out? 7 windows are open"
key Right
key Return
settle
expect_in "log out, once chosen, quits niri" "$(cat "$FAKE_LOG")" '"quit"'
expect_eq "and the menu closes" "$(surface_of session-menu)" ""

finish "the questions of the session menu"
