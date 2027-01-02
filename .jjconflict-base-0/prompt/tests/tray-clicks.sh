#!/usr/bin/env bash
# The clicks and the wheel of a tray item reach the program: the left click is Activate, the middle click is
# SecondaryActivate, and a notch of the wheel down is one Scroll of -120 (up and left are positive, as the program sends them).
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake dbus="$FAKES/tray.json" --fake time="$FAKES/clock.json"
insp clock.advance by=200 >/dev/null

bar=bar-HEADLESS-1
insp click surface="$bar" node=#tray-network >/dev/null
insp wait >/dev/null
expect_in "a left click calls Activate on the network item" "$(fake_log dbus Activate)" '"method":"Activate"'

insp click surface="$bar" node=#tray-network button=middle >/dev/null
insp wait >/dev/null
expect_in "a middle click calls SecondaryActivate" "$(fake_log dbus SecondaryActivate)" '"method":"SecondaryActivate"'

insp scroll surface="$bar" node=#tray-network dy=48 >/dev/null
insp wait >/dev/null
scroll=$(fake_log dbus Scroll)
expect_in "a notch of the wheel down is a Scroll of -120" "$scroll" '"Int32":-120'
expect_in "the scroll is vertical" "$scroll" '"Str":"vertical"'

finish
