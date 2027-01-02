#!/usr/bin/env bash
# The tray follows its items: an item that goes leaves the bar and comes back, an attention dot comes and goes with the
# item's state, and a menu that is open closes when its item goes. Its icon moves with the others while its menu is open.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake dbus="$FAKES/tray-follow.json" --fake time="$FAKES/clock.json"
bar=bar-HEADLESS-1
s=$(stage_of HEADLESS-1)
insp clock.advance by=200 >/dev/null
expect_node "an item that asks for attention gets its dot" "$bar" tray-dot-battery
expect_no_node "an item that does not ask for attention has no dot" "$bar" tray-dot-network

insp clock.advance by=600 >/dev/null
expect_no_node "an item that goes leaves the bar" "$bar" tray-discord

insp clock.advance by=400 >/dev/null
expect_node "an item that comes back is on the bar again" "$bar" tray-discord

# The menu of the network item is open when the discord item goes again: its icon moves right by one cell and a gap
# (32 px), and the menu stays. The frame glides in, so it is read once it has come to rest (at 2.2 s, and again at 3.3 s,
# when the discord item has been gone for 0.8 s).
insp click surface="$bar" node=#tray-network button=right >/dev/null
insp clock.advance by=1000 >/dev/null
before=$(painted_of "$s" tray-menu-cursor | awk '{ print $1 + $3 / 2 }')
insp clock.advance by=1100 >/dev/null
expect_no_node "the discord item has gone again" "$bar" tray-discord
after=$(painted_of "$s" tray-menu-cursor | awk '{ print $1 + $3 / 2 }')
expect_num "the menu moves with its icon" "$(awk -v a="$after" -v b="$before" 'BEGIN { print a - b }')" "32"
expect_text "the menu is still open" "$s" "Wi-Fi"

# The network item goes while its menu is open: the menu closes with it.
insp clock.advance by=500 >/dev/null
expect_no_text "the menu closes when its item goes" "$s" "Wi-Fi"
expect_in "and the stage is click-through again" "$(insp --json tree surface="$s")" '"click_through":true'

finish
