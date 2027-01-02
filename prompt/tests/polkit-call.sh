#!/usr/bin/env bash
# `kachel call polkit refuse` refuses the question that is shown, without a click, and says so when there is none.
source "$(dirname "$0")/lib.sh"
export KACHEL_POLKIT_HELPER="$FAKES/polkit-helper.sh" XDG_SESSION_ID=1

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/polkit-dbus-two.json"
dialog_shown() { [ -n "$(surface_of polkit-field)" ]; }
dialog_gone() { [ -z "$(surface_of polkit-dialog)" ]; }

insp clock.advance by=1500 >/dev/null
wait_until dialog_shown
insp wait >/dev/null
expect_text "the first question is shown" "$(surface_of polkit-dialog)" "1 of 2"

insp call target=polkit name=refuse >/dev/null
for i in $(seq 1 200); do insp wait >/dev/null; insp find id=polkit-position | grep -q 'text="1 of' || break; sleep 0.05; done
expect_text "the refused question gives way to the second" "$(surface_of polkit-dialog)" "Second"

insp call target=polkit name=refuse >/dev/null
for i in $(seq 1 200); do insp wait >/dev/null; dialog_gone && break; sleep 0.05; done
expect_eq "refusing the last question closes the dialog" "$(surface_of polkit-dialog)" ""
expect_in "with no question the call says so" "$(insp call target=polkit name=refuse 2>&1)" "there is no question"

finish "kachel call polkit refuse refuses the shown question"
