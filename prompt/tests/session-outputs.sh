#!/usr/bin/env bash
# Two monitors: the menu is one floating surface, on the monitor whose prompt was clicked; a right click on the other
# monitor's prompt moves it there, and the call opens it on the monitor with the focus.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/session.json"

insp click surface=bar-DP-2 node=#prompt button=right >/dev/null
settle
m=$(surface_of session-menu)
expect_in "a right click on the prompt of the second monitor opens the menu there" "$(insp --json tree surface="$m")" '"output":"DP-2"'

# A press outside the menu closes it, and that press is consumed: the menu is not opened by the prompt it lands on.
insp click surface=bar-DP-1 node=#prompt button=right >/dev/null
settle
expect_eq "a press on the other monitor's prompt closes the menu" "$(surface_of session-menu)" ""
insp click surface=bar-DP-1 node=#prompt button=right >/dev/null
settle
m=$(surface_of session-menu)
expect_in "the next right click opens the menu on the first monitor" "$(insp --json tree surface="$m")" '"output":"DP-1"'
expect_eq "there is one menu" "$(insp --json find id=session-menu | grep -o '"surface":"panel-[0-9]*"' | wc -l)" "1"

# The call opens the menu on the monitor with the focus: the menu moves there from the second monitor, and a second call closes it.
insp click surface=bar-DP-2 node=#prompt button=right >/dev/null
settle
insp call target=session name=toggle >/dev/null
settle
m=$(surface_of session-menu)
expect_in "the call moves the menu to the monitor with the focus" "$(insp --json tree surface="$m")" '"output":"DP-1"'
insp call target=session name=toggle >/dev/null
settle
expect_eq "the second call closes the menu" "$(surface_of session-menu)" ""

finish "the session menu on two monitors"
