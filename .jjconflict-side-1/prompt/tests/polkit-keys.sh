#!/usr/bin/env bash
# The administrator question by the keyboard alone: Tab moves to the refuse button, Enter refuses; the next question takes
# the password typed in its field, and Enter answers it. Nothing is clicked.
source "$(dirname "$0")/lib.sh"
export KACHEL_POLKIT_HELPER="$FAKES/polkit-helper.sh" XDG_SESSION_ID=1

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/polkit-dbus-two.json"
insp clock.advance by=1500 >/dev/null
dialog_shown() { [ -n "$(surface_of polkit-field)" ]; }
wait_until dialog_shown
insp wait >/dev/null
P=$(surface_of polkit-dialog)
dialog_gone() { [ -z "$(surface_of polkit-dialog)" ]; }
expect_in "the field has the focus when the question opens" "$(insp --json tree surface="$P")" '"focused":true'

# Tab reaches the details, Enter opens them: the action id is shown, and the question is still the first one.
insp key surface="$P" key=Tab >/dev/null
insp key surface="$P" key=Return >/dev/null
insp wait >/dev/null
expect_text "Tab and Enter open the details of the question" "$P" "org.example.make"
expect_no_text "the details refuse nothing" "$P" "Second"

insp key surface="$P" key=Tab >/dev/null
insp key surface="$P" key=Return >/dev/null
insp wait >/dev/null
expect_text "Tab and Enter refuse the first question" "$P" "Second"
expect_text "the second question says it is the only one left" "$P" "Password:"
expect_no_text "and it shows no place in a row any more" "$P" "1 of 2"

insp type surface="$P" text=right >/dev/null
insp key surface="$P" key=Return >/dev/null
wait_until dialog_gone
insp wait >/dev/null
expect_eq "Enter with the right password closes the dialog" "$(surface_of polkit-dialog)" ""

finish "the question is answered and refused by the keyboard alone"
