#!/usr/bin/env bash
# `kachel call workspaces previous` on the first workspace of the focused monitor has no workspace to go to:
# it answers with an error and asks niri for nothing.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"

answer=$(kachel call --socket "$SOCK" workspaces previous 2>&1)
expect_status "there is no previous workspace, so the call fails" "$?" "1"
expect_in "the error says there is none" "$answer" "no previous workspace"

requests=$(cat "$FAKE_LOG" 2>/dev/null)
expect_not_in "niri is asked for nothing" "$requests" "FocusWorkspace"

finish
