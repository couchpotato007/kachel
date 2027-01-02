#!/usr/bin/env bash
# Without an item that is shown there is no tray: no pill, no gap, and the clock keeps its place at the right edge.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake dbus="$FAKES/tray-passive.json" --fake time="$FAKES/clock.json"
insp clock.advance by=200 >/dev/null

bar=bar-HEADLESS-1
expect_no_node "a passive item alone shows no pill" "$bar" tray-bluetooth
expect_no_node "and there is no tray at all" "$bar" tray
expect_text "the clock is still shown" "$bar" "14:32"
right=$(bounds_of "$bar" clock-pill | awk '{ print $1 + $3 }')
expect_num "the clock pill ends 14 px from the right edge, as with no tray" "$right" "1906"

finish
