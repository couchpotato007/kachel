#!/usr/bin/env bash
# `kachel call workspaces next` focuses the workspace after the focused one on the focused monitor.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"

# On DP-1 the focused workspace is 1 (id 1), and the next one is 2 (id 2).
kachel call --socket "$SOCK" workspaces next >/dev/null 2>&1
expect_status "the call answers" "$?" "0"

requests=$(cat "$FAKE_LOG" 2>/dev/null)
expect_in "next asks niri for the id 2" "$requests" '"FocusWorkspace":{"reference":{"Id":2}}'
expect_not_in "next does not go to the other monitor" "$requests" '"Id":4'

finish
