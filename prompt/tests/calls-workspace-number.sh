#!/usr/bin/env bash
# `kachel call workspaces focus N` goes to the workspace with the number N on the focused monitor, and says so
# when there is none.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"

listed=$(kachel call --socket "$SOCK" --list 2>&1)
expect_in "the shell offers the focus call" "$listed" "workspaces focus(n: int): Result[(), string]"
expect_in "the shell offers the next call" "$listed" "workspaces next"
expect_in "the shell offers the previous call" "$listed" "workspaces previous"

# The focused monitor is DP-1, whose workspace 3 has the id 3.
kachel call --socket "$SOCK" workspaces focus 3 >/dev/null 2>&1
expect_status "the call answers" "$?" "0"

# There is no workspace 9 on DP-1: the call answers with an error and asks niri for nothing.
missing=$(kachel call --socket "$SOCK" workspaces focus 9 2>&1)
expect_status "a number with no workspace on the focused monitor is an error" "$?" "1"
expect_in "the error says which workspace is missing" "$missing" "workspace 9"

requests=$(cat "$FAKE_LOG" 2>/dev/null)
expect_in "the focus of workspace 3 asks niri for the id 3" "$requests" '"FocusWorkspace":{"reference":{"Id":3}}'
expect_not_in "nothing is asked for the second monitor" "$requests" '"Id":5'

finish
