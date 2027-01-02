#!/usr/bin/env bash
# A wrong answer that the service words in its own way (not as a wrong password) is shown in those words, and is not
# called "wrong password".
source "$(dirname "$0")/lib.sh"
export KACHEL_POLKIT_HELPER="$FAKES/polkit-helper.sh" XDG_SESSION_ID=1 POLKIT_STAND_IN=other

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/polkit-dbus.json"
insp clock.advance by=1500 >/dev/null
dialog_shown() { [ -n "$(surface_of polkit-field)" ]; }
wait_until dialog_shown
insp wait >/dev/null
P=$(surface_of polkit-dialog)
error_is() { insp find surface="$P" id=polkit-error | grep -q "$1"; }

insp click surface="$P" node=#polkit-field >/dev/null
insp type surface="$P" text=nope >/dev/null
insp key surface="$P" key=Return >/dev/null
wait_until error_is 'Fingerprint not read, use the password.'
expect_text "the service's words are shown as they are" "$P" "Fingerprint not read, use the password."
expect_no_text "and they are not called a wrong password" "$P" "wrong password"

finish "the service's own words for a wrong answer are shown, not a wrong password"
