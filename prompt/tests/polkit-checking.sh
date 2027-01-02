#!/usr/bin/env bash
# While the helper checks the password, the field is locked: it is replaced by "checking", the button says checking, and
# the right answer ends the question when the helper says so.
source "$(dirname "$0")/lib.sh"
export KACHEL_POLKIT_HELPER="$FAKES/polkit-helper.sh" XDG_SESSION_ID=1 POLKIT_STAND_IN=slow

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/polkit-dbus.json"
insp clock.advance by=1500 >/dev/null
dialog_shown() { [ -n "$(surface_of polkit-field)" ]; }
wait_until dialog_shown
insp wait >/dev/null
P=$(surface_of polkit-dialog)
checking_shown() { insp find surface="$P" id=polkit-checking | grep -q checking; }
dialog_gone() { [ -z "$(surface_of polkit-dialog)" ]; }

insp click surface="$P" node=#polkit-field >/dev/null
insp type surface="$P" text=right >/dev/null
insp key surface="$P" key=Return >/dev/null
wait_until checking_shown
expect_text "the line says checking while the helper checks" "$P" "checking…"
expect_node "the button says checking" "$P" "polkit-allow"
expect_text "the button says checking" "$P" "checking"
expect_no_node "the field is locked: it is not there while the answer is checked" "$P" "polkit-field"

# The dialog leaves with its exit glide, which the fake clock runs only while the shell is waited for.
for i in $(seq 1 200); do insp wait >/dev/null; dialog_gone && break; sleep 0.05; done
expect_eq "the right answer ends the question, and the dialog closes" "$(surface_of polkit-dialog)" ""

finish "while the answer is checked the field is locked, and the right answer closes the dialog"
