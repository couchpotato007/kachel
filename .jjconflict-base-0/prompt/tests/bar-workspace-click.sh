#!/usr/bin/env bash
# A click on a workspace mark asks niri to focus that workspace, on the monitor of the bar that was clicked.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"

# The second monitor's workspace 2 has the id 5 in the fake niri.
insp click surface=bar-DP-2 node=#ws-2 >/dev/null
# The first monitor's workspace 3 has the id 3.
insp click surface=bar-DP-1 node=#ws-3 >/dev/null

requests=$(fake_log niri FocusWorkspace)
expect_in "the click on the second monitor's workspace 2 asks for the id 5" "$requests" '"FocusWorkspace":{"reference":{"Id":5}}'
expect_in "the click on the first monitor's workspace 3 asks for the id 3" "$requests" '"FocusWorkspace":{"reference":{"Id":3}}'

# The same requests, in the file that the run writes as they happen (--fake-log).
stop_shell
written=$(cat "$FAKE_LOG" 2>/dev/null)
expect_in "the run writes the request to the fake log" "$written" '"FocusWorkspace":{"reference":{"Id":5}}'

finish
