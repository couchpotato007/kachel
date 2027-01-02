#!/usr/bin/env bash
# The program that asks is named on the left, and the count of the questions on the right edge of the same line.
# The fake names process 1, whose name depends on where the test runs.
source "$(dirname "$0")/lib.sh"
export KACHEL_POLKIT_HELPER="$FAKES/polkit-helper.sh" XDG_SESSION_ID=1

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/polkit-dbus-program.json"
insp clock.advance by=1500 >/dev/null
dialog_shown() { [ -n "$(surface_of polkit-field)" ]; }
wait_until dialog_shown
insp wait >/dev/null
P=$(surface_of polkit-dialog)

expect_text "the program that asks is named" "$P" "for $(cat /proc/1/comm)"
expect_no_node "with one question there is no count" "$P" "polkit-position"
finish "the program that asks is named"
