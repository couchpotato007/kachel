#!/usr/bin/env bash
# Without a helper program the dialog says so in Kachel's words, and shows no field for a password that cannot be asked.
source "$(dirname "$0")/lib.sh"
export KACHEL_POLKIT_HELPER="$TMP/no-such-helper" XDG_SESSION_ID=1

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/polkit-dbus.json"
insp clock.advance by=1500 >/dev/null
line_is() { insp find surface="$(surface_of polkit-dialog)" id=polkit-error | grep -q "$1"; }
wait_until line_is "polkit's helper is not here"
insp wait >/dev/null
P=$(surface_of polkit-dialog)
expect_text "the line says the helper is not here, in its words" "$P" "polkit's helper is not here"
expect_no_text "it is not a wrong password" "$P" "wrong password"
expect_no_node "there is no field without a helper" "$P" "polkit-field"

finish "without a helper the dialog says so in words"
