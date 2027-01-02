#!/usr/bin/env bash
# The launcher opened by the prompt sign while a panel hangs on the bar, and again after it went: each line of keys has
# an id of its own, so no two elements of one surface share one (the run's log is checked at the end of every test).
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
insp wait >/dev/null

insp click surface=bar-DP-1 node=#clock-pill >/dev/null
insp wait >/dev/null
insp click surface=bar-DP-1 node=#prompt >/dev/null
insp wait >/dev/null
expect_in "the launcher is open" "$(insp --json find id=launcher-field)" '"launcher-field"'

# The session menu beside a panel, likewise.
insp click surface=bar-DP-1 node=#prompt >/dev/null
insp wait >/dev/null
insp click surface=bar-DP-1 node=#clock-pill >/dev/null
insp wait >/dev/null
insp click surface=bar-DP-1 node=#prompt button=right >/dev/null
insp wait >/dev/null

expect_in "the session menu is open" "$(insp --json find id=session-list)" 'session-list'

finish "the launcher and the session menu beside a panel"
