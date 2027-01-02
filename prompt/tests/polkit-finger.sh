#!/usr/bin/env bash
# A step with no prompt (a finger on the reader): no field and no allow button, the helper's text is shown, refuse still
# works, and the helper's own success ends the question.
source "$(dirname "$0")/lib.sh"
export KACHEL_POLKIT_HELPER="$FAKES/polkit-helper.sh" XDG_SESSION_ID=1 POLKIT_STAND_IN=wait

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/polkit-dbus.json"
insp clock.advance by=1500 >/dev/null
dialog_shown() { [ -n "$(surface_of polkit-dialog)" ]; }
wait_until dialog_shown
insp wait >/dev/null
P=$(surface_of polkit-dialog)
dialog_gone() { [ -z "$(surface_of polkit-dialog)" ]; }

note_shown() { insp find surface="$P" id=polkit-note | grep -q "Place your finger"; }
wait_until note_shown
expect_text "the helper says what to do" "$P" "Place your finger on the reader"
expect_no_node "there is no field without a prompt" "$P" "polkit-field"
expect_no_text "and no allow button" "$P" "allow"
expect_node "refuse is there" "$P" "polkit-refuse"

for i in $(seq 1 200); do insp wait >/dev/null; dialog_gone && break; sleep 0.05; done
expect_eq "the helper's success ends the question" "$(surface_of polkit-dialog)" ""

finish "a finger on the reader shows what to do, and the helper's success ends the question"
