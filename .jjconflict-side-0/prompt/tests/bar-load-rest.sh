#!/usr/bin/env bash
# The load at rest: a value that moves by less than a pixel of its bar draws nothing, so the bar of each monitor stays still;
# a change that can be seen draws once, without a motion.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake system="$FAKES/system-wander.json"
settings_call settings open bar >/dev/null; settle
w=$(settings_window)
expect_no_node "the load is not used by default" bar-DP-1 load
insp key surface="$w" key=Return >/dev/null
insp click surface="$w" node=#bar-load >/dev/null
insp key surface="$w" key=space >/dev/null; settle
expect_node "the load is in the bar" bar-DP-1 load
insp clock.advance by=2500 >/dev/null; settle
before=$(frames_of bar-DP-1)
insp clock.advance by=8000 >/dev/null; settle
expect_num "a change of a hundredth draws no frame" "$(( $(frames_of bar-DP-1) - before ))" 0
before=$(frames_of bar-DP-1)
insp clock.advance by=12000 >/dev/null; settle
n=$(( $(frames_of bar-DP-1) - before ))
expect_eq "a change that is seen draws, but no motion ($n frames)" "$([ "$n" -ge 1 ] && [ "$n" -le 3 ] && echo yes || echo no)" yes
finish "the load draws only what can be seen"
