#!/usr/bin/env bash
# The tray is on every bar: each monitor shows the items, and a menu opens on the bar that was clicked only.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake dbus="$FAKES/tray.json" --fake time="$FAKES/clock.json"
insp clock.advance by=200 >/dev/null

expect_node "the first monitor has the network item" bar-DP-1 tray-network
expect_node "the second monitor has the network item" bar-DP-2 tray-network

s1=$(stage_of DP-1)
s2=$(stage_of DP-2)
insp click surface=bar-DP-2 node=#tray-network button=right >/dev/null
insp wait >/dev/null
expect_text "the menu opens on the monitor that was clicked" "$s2" "Wi-Fi"
expect_no_text "and not on the other one" "$s1" "Wi-Fi"

finish
