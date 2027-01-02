#!/usr/bin/env bash
# The administrator question: what asks and why, the details, the accounts, the step with its field, and the answers. It
# shows on the focused monitor only, in the centre of it, and a long message breaks over lines.
source "$(dirname "$0")/lib.sh"
export KACHEL_POLKIT_HELPER="$FAKES/polkit-helper.sh" XDG_SESSION_ID=1

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/polkit-dbus-two.json"
insp clock.advance by=1500 >/dev/null
dialog_shown() { [ -n "$(surface_of polkit-field)" ]; }
wait_until dialog_shown
insp wait >/dev/null

P=$(surface_of polkit-dialog)
expect_eq "the question opens a panel of its own" "${P:+yes}" "yes"
expect_text "the title of the dialog is administrator" "$P" "administrator"
expect_text "the message says what asks" "$P" "Make a change to the system, and this"
expect_text "a long message breaks over the next line" "$P" "message is quite long so that it has to"
expect_text "the last line of the message is there too" "$P" "break over several lines of the dialog"
expect_text "a question that waits behind another says its place" "$P" "1 of 2"
read -r ax ay aw ah <<< "$(bounds_of "$P" polkit-accounts)"
expect_num "the accounts list is as wide as the dialog, 420 px" "$aw" "420"
read -r px py pw ph <<< "$(bounds_of "$P" polkit-position)"
read -r fx fy fw fh <<< "$(bounds_of "$P" polkit-field)"
expect_num "the count ends at the right edge, where the field ends" \
  "$(awk -v a="$px" -v b="$pw" 'BEGIN { print a + b }')" "$(awk -v a="$fx" -v b="$fw" 'BEGIN { print a + b }')"
expect_no_text "the action id is hidden until details open" "$P" "org.example.make"
expect_node "the details row is there" "$P" "polkit-details"
expect_node "the accounts are a list, as there are two" "$P" "polkit-accounts-1-name"
expect_text "the first account is named by its id, as it has no name" "$P" "uid 4242"
expect_text "the step words the service" "$P" "Password:"
expect_node "the field is there for the password" "$P" "polkit-field"
expect_text "the refuse button is there" "$P" "refuse"
expect_text "the allow button is there" "$P" "allow"
expect_no_node "no dialog on the other monitor" "bar-DP-2" "polkit-dialog"

insp click surface="$P" node=#polkit-details >/dev/null
insp wait >/dev/null
expect_text "details open and show the action id" "$P" "org.example.make"

finish "the question shows what asks, the accounts, the step and its answers"
