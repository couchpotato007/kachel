#!/usr/bin/env bash
# With Caps Lock on, a refused password gives the reason "caps lock is on" instead of "wrong password".
source "$(dirname "$0")/lib.sh"

start_lock "$ROOT/lock" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake lock="$FAKES/lock.json" --fake keyboard="$FAKES/keyboard-caps.json"

insp type surface=lock-DP-1 text=wrong >/dev/null
insp key surface=lock-DP-1 key=Return >/dev/null
insp clock.advance by=300 >/dev/null
expect_text "the reason is that Caps Lock is on" lock-DP-1 "caps lock is on"
expect_no_text "not the wrong password" lock-DP-1 "wrong password"

finish "the lock screen with Caps Lock on"
