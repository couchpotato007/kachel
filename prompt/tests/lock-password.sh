#!/usr/bin/env bash
# A typed password is in no output, log or answer: the lock is run with a password, the password is typed and
# checked, and every text the run gives (its output, its errors, the inspector's tree, find, state and logs) is searched
# for it; the dots of the field are what is seen instead.
source "$(dirname "$0")/lib.sh"

start_lock "$ROOT/lock" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake lock="$FAKES/lock.json"

insp type surface=lock-DP-1 text=hunter2 >/dev/null
insp key surface=lock-DP-1 key=Return >/dev/null 2>&1
insp clock.advance by=300 >/dev/null
insp type surface=lock-DP-1 text=hunter2 >/dev/null

everything=$(
  insp tree
  insp --json tree
  insp find surface=lock-DP-1 type=TextField
  insp --json find surface=lock-DP-1 id=password
  insp state.get path=main
  insp logs
  insp --json logs
  insp key surface=lock-DP-1 key=Escape
  cat "$LOG"
)
expect_not_in "the password is in no answer of the inspector" "$everything" "hunter2"
expect_in "the field shows its dots" "$everything" "•••••••"

insp clock.advance by=300 >/dev/null
insp key surface=lock-DP-1 key=Return >/dev/null 2>&1
# the right password ends the lock, so the inspector is gone after this
insp clock.advance by=2000 >/dev/null 2>&1
wait_exit
expect_status "the right password opens the session" "$?" "0"
PID=""
expect_not_in "the password is in the output of the run" "$(cat "$LOG")" "hunter2"

finish "a typed password is in no output"
