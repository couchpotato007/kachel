#!/usr/bin/env bash
# A wrong password: the line under the field says so, the field is emptied and shakes once, and the try goes on. The
# right password then ends the question, and the dialog closes.
source "$(dirname "$0")/lib.sh"
export KACHEL_POLKIT_HELPER="$FAKES/polkit-helper.sh" XDG_SESSION_ID=1

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/polkit-dbus.json"
insp clock.advance by=1500 >/dev/null
dialog_shown() { [ -n "$(surface_of polkit-field)" ]; }
wait_until dialog_shown
insp wait >/dev/null
P=$(surface_of polkit-dialog)
error_is() { insp find surface="$P" id=polkit-error | grep -q "$1"; }
dialog_gone() { [ -z "$(surface_of polkit-dialog)" ]; }

insp click surface="$P" node=#polkit-field >/dev/null
insp type surface="$P" text=hunter2 >/dev/null
insp key surface="$P" key=Return >/dev/null
wait_until error_is 'wrong password'
expect_text "the line under the field says wrong password" "$P" "wrong password"
expect_in "the field is emptied by the wrong answer" "$(insp --json state.get path=polkit)" '"typed":""'

# The shake: the field is moved by the first step at once, and the clock moves it on step by step, then it rests.
expect_in "the field moves out first" "$(insp --json state.get path=polkit)" '"nudge":10.0'
insp clock.advance by=60 >/dev/null
expect_in "then it moves back the other way" "$(insp --json state.get path=polkit)" '"nudge":-10.0'
insp wait >/dev/null
expect_in "and it rests at its place" "$(insp --json state.get path=polkit)" '"nudge":0.0'

# The try goes on: the field has the focus again, and the right password ends the question.
expect_node "the field is back for the next try" "$P" "polkit-field"
insp click surface="$P" node=#polkit-field >/dev/null
insp type surface="$P" text=right >/dev/null
insp key surface="$P" key=Return >/dev/null
wait_until dialog_gone
insp wait >/dev/null
expect_eq "the right password closes the dialog" "$(surface_of polkit-dialog)" ""

finish "a wrong password is told, the field shakes and empties, and the right one ends the question"
