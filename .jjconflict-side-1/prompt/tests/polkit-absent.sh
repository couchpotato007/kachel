#!/usr/bin/env bash
# Without polkit on the bus nothing shows, and nothing fails: no dialog, no line in the logs, and no panic.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
insp clock.advance by=1500 >/dev/null
insp wait >/dev/null

expect_no_node "no dialog without polkit" "bar-DP-1" "polkit-dialog"
expect_no_node "no dialog on the other monitor either" "bar-DP-2" "polkit-dialog"
expect_in "the state says nothing is typed" "$(insp --json state.get path=polkit)" '"typed":""'
# A run without a bus has lines of the bus and of the session part; this part adds none.
expect_eq "the part adds no line to the logs" "$(insp logs | grep -ci polkit)" "0"
expect_not_in "no panic" "$(cat "$LOG")" "panic["

finish "without polkit nothing shows and nothing fails"
