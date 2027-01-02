#!/usr/bin/env bash
# A question that polkit takes back (its caller gave up) closes the dialog, with no answer given.
source "$(dirname "$0")/lib.sh"
export KACHEL_POLKIT_HELPER="$FAKES/polkit-helper.sh" XDG_SESSION_ID=1

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/polkit-dbus-cancel.json"
dialog_shown() { [ -n "$(surface_of polkit-field)" ]; }
dialog_gone() { [ -z "$(surface_of polkit-dialog)" ]; }

insp clock.advance by=1500 >/dev/null
wait_until dialog_shown
insp wait >/dev/null
expect_node "the question is shown before polkit takes it back" "$(surface_of polkit-dialog)" "polkit-field"

insp clock.advance by=1000 >/dev/null
for i in $(seq 1 200); do insp wait >/dev/null; dialog_gone && break; sleep 0.05; done
expect_eq "the cancelled question closes the dialog" "$(surface_of polkit-dialog)" ""
expect_in "and nothing of it is kept" "$(insp --json state.get path=polkit)" '"typed_for":-1'

finish "a question that polkit takes back closes the dialog"
