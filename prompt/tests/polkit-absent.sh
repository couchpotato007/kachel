#!/bin/bash
# Without polkit on the bus nothing shows, and nothing fails: no dialog, no line in the logs, and no panic.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
insp clock.advance by=1500 >/dev/null
insp wait >/dev/null

expect_no_node "no dialog without polkit" "bar-DP-1" "polkit-dialog"
expect_no_node "no dialog on the other monitor either" "bar-DP-2" "polkit-dialog"
expect_in "the state says nothing is typed" "$(insp --json state.get path=polkit)" '"typed":""'
# The one warning that a run without a bus gives (W0021, of the bus) is the bus's own; the part adds no line.
expect_eq "the part adds no line to the logs" "$(insp logs | grep -v 'W0021' | grep -c .)" "0"
expect_not_in "no panic" "$(cat "$LOG")" "panic["

finish "without polkit nothing shows and nothing fails"
