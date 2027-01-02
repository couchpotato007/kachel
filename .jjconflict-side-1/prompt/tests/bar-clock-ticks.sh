#!/usr/bin/env bash
# The clock shows the hour and the minute of the time now, and changes when the minute does.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json"

expect_text "the clock at the start" bar-DP-1 "14:32"

insp clock.advance by=59000 >/dev/null
expect_text "the clock at 14:32:59 still shows the minute 32" bar-DP-1 "14:32"

insp clock.advance by=1000 >/dev/null
expect_text "the clock at 14:33:00 shows the minute 33" bar-DP-1 "14:33"
expect_no_text "the old minute is gone" bar-DP-1 "14:32"

finish
