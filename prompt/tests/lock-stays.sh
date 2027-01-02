#!/usr/bin/env bash
# The lock screen stays when the shell ends: the lock is its own program, and it goes on answering after the shell that
# started the session's lock has been stopped.
source "$(dirname "$0")/lib.sh"

SOCK="$TMP/lock.sock"
start_lock "$ROOT/lock" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake lock="$FAKES/lock.json"
lock_pid=$PID
lock_sock=$SOCK
PID=""

SOCK="$TMP/shell.sock"
LOG="$TMP/shell.log"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json"
expect_text "the shell shows its clock while the lock runs" bar-DP-1 "14:32"
stop_shell

SOCK="$lock_sock"
PID="$lock_pid"
expect_text "the lock screen still shows the clock when the shell has ended" lock-DP-1 "14:32"
expect_eq "the lock is still running" "$(kill -0 "$lock_pid" 2>/dev/null && echo yes)" "yes"

finish "the lock screen stays when the shell ends"
