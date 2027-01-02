#!/usr/bin/env bash
# The tray: each item that is not passive has its pill in the bar, with its icon or its letter; an item that asks for
# attention has an accent dot; a passive item has no pill at all.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake dbus="$FAKES/tray.json" --fake time="$FAKES/clock.json"
insp clock.advance by=200 >/dev/null

bar=bar-HEADLESS-1
expect_node "the network item has its pill" "$bar" tray-network
expect_node "the discord item has its pill" "$bar" tray-discord
expect_no_node "a passive item has no pill" "$bar" tray-bluetooth
expect_text "an item without a picture or a file of its icon shows its first letter" "$bar" "d"
expect_node "an item that asks for attention has an accent dot" "$bar" tray-dot-battery
expect_no_node "an item that does not ask for attention has no dot" "$bar" tray-dot-network

finish
