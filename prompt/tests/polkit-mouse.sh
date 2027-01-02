#!/bin/bash
# The administrator question by mouse: details open, an account is chosen from the list (the helper starts again for it),
# the password is given by Allow, and Refuse ends the second question.
source "$(dirname "$0")/lib.sh"
export KACHEL_POLKIT_HELPER="$FAKES/polkit-helper.sh" XDG_SESSION_ID=1 POLKIT_STAND_IN_LOG="$TMP/helper.log"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/polkit-dbus-two.json"
insp clock.advance by=1500 >/dev/null
dialog_shown() { [ -n "$(surface_of polkit-field)" ]; }
wait_until dialog_shown
insp wait >/dev/null
P=$(surface_of polkit-dialog)
dialog_gone() { [ -z "$(surface_of polkit-dialog)" ]; }
helper_runs() { [ -f "$TMP/helper.log" ] && wc -l <"$TMP/helper.log" || echo 0; }

insp click surface="$P" node=#polkit-details >/dev/null
insp wait >/dev/null
expect_text "the details open" "$P" "org.example.make"

expect_eq "the helper is started for each of the two questions" "$(helper_runs | tr -d ' ')" "2"
insp click surface="$P" node=#polkit-accounts-1 >/dev/null
insp wait >/dev/null
expect_eq "choosing the other account starts the helper again, for the first question" "$(helper_runs | tr -d ' ')" "3"
expect_in "the typed text is forgotten by the choice" "$(insp --json state.get path=polkit)" '"typed":""'

insp click surface="$P" node=#polkit-field >/dev/null
insp type surface="$P" text=right >/dev/null
insp click surface="$P" node=#polkit-allow >/dev/null
for i in $(seq 1 200); do insp wait >/dev/null; insp find id=polkit-position | grep -q 'text="1 of' || break; sleep 0.05; done
expect_text "the second question is shown once the first is allowed" "$P" "Second"

insp click surface="$P" node=#polkit-refuse >/dev/null
for i in $(seq 1 200); do insp wait >/dev/null; dialog_gone && break; sleep 0.05; done
expect_eq "refuse ends the last question, and the dialog closes" "$(surface_of polkit-dialog)" ""

finish "the question is answered, refused and chosen by mouse"
