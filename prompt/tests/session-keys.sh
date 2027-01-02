#!/usr/bin/env bash
# The session menu by keyboard alone: `kachel call session toggle` opens it on the monitor with the focus; the arrows
# move the cursor, a letter chooses its row without running it, Enter runs the row, and Escape closes the menu. The
# letters of the panels (h, j, k, l) do nothing here.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/session.json"

insp call target=session name=toggle >/dev/null
settle
m=$(surface_of session-menu)
expect_in "the call opens the menu" "$m" "panel-"
expect_in "it is on the monitor with the focus" "$(insp --json tree surface="$m")" '"output":"DP-1"'
cursor() { insp --json state.get path=session | grep -oE '"cursor":[0-9]+' | grep -oE '[0-9]+$'; }
key() { insp key surface="$m" key="$@" >/dev/null; }

expect_eq "the cursor starts on the first row" "$(cursor)" "0"
key Down
expect_eq "Down moves the cursor to the second row" "$(cursor)" "1"
key Down; key Down; key Down; key Down
expect_eq "the cursor stops at the last row" "$(cursor)" "5"
key Down
expect_eq "Down stays on the last row" "$(cursor)" "5"
key End
expect_eq "End goes to the last row" "$(cursor)" "5"
key Home
expect_eq "Home goes to the first row" "$(cursor)" "0"

key j
key k
key l
expect_eq "j, k and l do not move the cursor here" "$(cursor)" "0"
key h
expect_eq "h is the letter of hibernate, so it chooses that row" "$(cursor)" "3"
key Home

key s
expect_eq "the letter s chooses the row suspend" "$(cursor)" "2"
key Home
key s
expect_eq "a letter does not run its row" "$(grep -c '"method":"Suspend"' "$FAKE_LOG")" "0"
expect_text "the menu is still open" "$m" "suspend"

key Return
settle
expect_in "Enter runs the chosen row" "$(cat "$FAKE_LOG")" '"method":"Suspend"'
expect_eq "and the menu closes" "$(surface_of session-menu)" ""

insp call target=session name=toggle >/dev/null
settle
m=$(surface_of session-menu)
key Escape
settle
expect_eq "Escape closes the menu" "$(surface_of session-menu)" ""

insp call target=session name=toggle >/dev/null
settle
m=$(surface_of session-menu)
key r
key Return
settle
expect_in "the letter r and Enter ask before a restart" "$(insp --json find surface="$m" id=session-question)" "restart?"
expect_eq "a restart does not run before the question is answered" "$(grep -c '"method":"Reboot"' "$FAKE_LOG")" "0"

finish "the session menu by keyboard alone"
