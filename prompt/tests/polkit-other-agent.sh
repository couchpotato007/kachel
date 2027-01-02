#!/usr/bin/env bash
# Another agent of the session holds polkit: the shell is told once, as a line in the logs, and is not fought. Its dialog
# does not open over the other agent's questions.
source "$(dirname "$0")/lib.sh"
export XDG_SESSION_ID=1

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/polkit-dbus-busy.json"
insp clock.advance by=1500 >/dev/null
insp wait >/dev/null
for i in $(seq 1 200); do insp logs | grep -q 'another authentication agent' && break; sleep 0.05; done
insp wait >/dev/null

expect_eq "the other agent is told once" "$(insp logs | grep -c 'another authentication agent')" "1"
expect_eq "the line is in the logs as output" "$(insp logs | grep -c '^out: administrator:')" "1"
expect_no_node "no dialog is opened" "bar-DP-1" "polkit-dialog"
expect_not_in "no panic" "$(cat "$LOG")" "panic["

finish "another agent of the session is told once and not fought"
