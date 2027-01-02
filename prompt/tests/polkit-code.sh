#!/usr/bin/env bash
# A step that asks for a code: the helper shows the text as it is typed, and the right code ends the question.
source "$(dirname "$0")/lib.sh"
export KACHEL_POLKIT_HELPER="$FAKES/polkit-helper.sh" XDG_SESSION_ID=1 POLKIT_STAND_IN=code

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/polkit-dbus.json"
insp clock.advance by=1500 >/dev/null
dialog_shown() { [ -n "$(surface_of polkit-field)" ]; }
wait_until dialog_shown
insp wait >/dev/null
P=$(surface_of polkit-dialog)
dialog_gone() { [ -z "$(surface_of polkit-dialog)" ]; }

expect_text "the step words the code" "$P" "Code:"
insp click surface="$P" node=#polkit-field >/dev/null
insp type surface="$P" text=123 >/dev/null
expect_in "the code is shown as typed, as the step is not secret" "$(insp --json find id=polkit-field)" '"text":"123"'
insp key surface="$P" key=Return >/dev/null
for i in $(seq 1 200); do insp wait >/dev/null; dialog_gone && break; sleep 0.05; done
expect_eq "the right code closes the dialog" "$(surface_of polkit-dialog)" ""

finish "a code is shown as it is typed, and the right one ends the question"
