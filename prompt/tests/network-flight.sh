#!/usr/bin/env bash
# The flight tile shows what the radios report: with Wi-Fi off it is on, and when another program switches Wi-Fi on while it is
# on, the tile is off at once. A press turns flight mode on or off by the radios.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network-flight.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
insp click surface=bar-DP-1 node=#control-pill >/dev/null; settle
c1=$(surface_of tile-flight)
expect_in "the flight tile is on while the radio is off" "$(insp find surface="$c1" type=Text)" 'text="on"'
expect_in "flight mode shows on with its name" "$(insp find surface="$c1" type=Text)" 'flight mode'

# The radio went off by hand, so nothing is recorded: a press still brings Wi-Fi back.
insp click surface="$c1" node=#tile-flight >/dev/null; settle
expect_in "a press brings Wi-Fi back though flight mode did not switch it off" "$(fake_log dbus WirelessEnabled)" '"Bool":true'

# Another program switches Wi-Fi on: the tile shows off, without a press.
insp clock.advance by=4000 >/dev/null; settle
expect_in "Wi-Fi switched on by another program turns the flight tile off" "$(insp find surface="$c1" type=Text)" 'text="off"'

# A press turns flight mode on: it switches the radio off again.
insp click surface="$c1" node=#tile-flight >/dev/null; settle
expect_in "a press on the flight tile switches Wi-Fi off" "$(fake_log dbus WirelessEnabled)" '"Bool":false'
finish "the flight tile follows the radios"
