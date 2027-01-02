#!/usr/bin/env bash
# A computer without a battery: the lock screen shows the clock and the date, and no battery line; the lock does not need
# logind either, so it works on a machine that has neither.
source "$(dirname "$0")/lib.sh"

start_lock "$ROOT/lock" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/logind.json" --fake lock="$FAKES/lock.json"
expect_text "the clock shows" lock-DP-1 "14:32"
expect_no_node "there is no battery line" lock-DP-1 lock-battery
expect_no_text "and no percent" lock-DP-1 "84 %"
finish "the lock screen without a battery"
