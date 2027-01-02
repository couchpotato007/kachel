#!/usr/bin/env bash
# Flight mode on the network page: a switch under Wi-Fi that shows the state of the flight tile of the control center (the same
# radios), turns flight mode on and off like the tile, and follows the radios when another program switches Wi-Fi on.
source "$(dirname "$0")/lib.sh"

# The last value that the fake got for the radio of Wi-Fi: false when flight mode switched it off, true when it came back.
last_wifi() { fake_log dbus WirelessEnabled | grep -o '"Bool":[a-z]*' | tail -1; }

# The fake of the flight tests: Wi-Fi is off at the start, so flight mode is on.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network-flight.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
insp click surface=bar-DP-1 node=#control-pill >/dev/null; settle
c1=$(surface_of tile-flight)
expect_in "the flight tile is on while the radio is off" "$(insp find surface="$c1" type=Text)" 'text="on"'

settings_call settings open network >/dev/null; settle
w1=$(settings_window)
expect_text "the page has the switch of flight mode" "$w1" "flight mode"
expect_node "the flight mode switch is a row of the page" "$w1" network.flight-switch
# The page says on, as the tile does: a press on the switch turns flight mode off, which brings Wi-Fi back.
insp click surface="$w1" node=#network.flight-switch >/dev/null; settle
expect_eq "a press on the switch of a flight mode that is on turns it off" "$(last_wifi)" '"Bool":true'
# Another program switches Wi-Fi on: the tile shows off, and the switch of the page follows at once.
insp clock.advance by=4000 >/dev/null; settle
expect_in "the tile shows off when Wi-Fi is on" "$(insp find surface="$c1" type=Text)" 'text="off"'
insp click surface="$w1" node=#network.flight-switch >/dev/null; settle
expect_eq "the switch of the page now turns flight mode on, which switches Wi-Fi off" "$(last_wifi)" '"Bool":false'
stop_shell

# The radios are on at the start: the page's switch says off, and the tile says off, so a press on the tile turns flight mode on
# and the page shows it too.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
settings_call settings open network >/dev/null; settle
w2=$(settings_window)
insp click surface="$w2" node=#network.flight-switch >/dev/null; settle
expect_eq "a press on the switch of an off flight mode turns Wi-Fi off" "$(last_wifi)" '"Bool":false'
stop_shell

finish "flight mode on the network page follows the radios and the tile"
