#!/usr/bin/env bash
# The network panel by mouse and by keys: a press on a row connects, disconnects or joins it, the Wi-Fi row switches the radio,
# a network that cannot be joined says why in its row for six seconds, and the keys move the focus.
# The rows: 0 is the Wi-Fi switch, then the networks connected first, then saved, then by strength (Home, Cafe, Ent, Office, Old).
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null
insp click surface=bar-DP-1 node=#network-pill >/dev/null; settle
s1=$(stage_of DP-1)

# The rows are as wide as the content of the panel (340 px less 14 px of padding on both sides), as the rows of the Bluetooth
# panel are: the cursor pill spans them, and the notes end at the padding of a row.
expect_num "the rows are as wide as the content" "$(bounds_of "$s1" network-items-0 | awk '{print $3}')" 312
expect_num "the cursor pill is as wide as the rows" "$(bounds_of "$s1" network-items-cursor | awk '{print $3}')" 312
expect_num "the notes end at the padding of the row" "$(awk -v r="$(bounds_of "$s1" network-items-0 | awk '{print $1 + $3}')" -v n="$(bounds_of "$s1" network-items-0-note | awk '{print $1 + $3}')" 'BEGIN { print r - n }')" 14

# The Wi-Fi row switches the radio off, the network service is asked.
insp click surface="$s1" node=#network-items-0 >/dev/null; settle
expect_in "a press on the Wi-Fi row asks the service to switch the radio" "$(fake_log dbus WirelessEnabled)" '"Bool":false'

# The connected network disconnects when its row is pressed.
insp click surface="$s1" node=#network-items-1 >/dev/null; settle
expect_in "a press on the connected row disconnects the Wi-Fi device" "$(fake_log dbus Disconnect)" '"method":"Disconnect"'

# An enterprise network cannot be joined: its row says so for six seconds, and nothing is sent.
insp click surface="$s1" node=#network-items-3 >/dev/null; settle
expect_text "an enterprise network says it is not supported, in its row" "$s1" "not supported"
expect_not_in "no join is sent for it" "$(fake_log dbus AddAndActivateConnection)" "AddAndActivateConnection"
insp clock.advance by=5000 >/dev/null; settle
expect_text "the note still stands after five seconds" "$s1" "not supported"
insp clock.advance by=2000 >/dev/null; settle
expect_no_text "the note is gone after six seconds" "$s1" "not supported"

# A press on a saved network that is not connected connects it through its saved connection.
insp click surface="$s1" node=#network-items-2 >/dev/null; settle
expect_in "a press on a saved network connects it" "$(fake_log dbus ActivateConnection)" 'ActivateConnection'

# The keys: Down moves the focus to the next row, and Enter presses it (the Wi-Fi row switches the radio).
insp key surface="$s1" key=Down >/dev/null; settle
insp key surface="$s1" key=Up >/dev/null; settle
insp key surface="$s1" key=Return >/dev/null; settle
expect_in "Enter on the focused Wi-Fi row asks the radio off" "$(fake_log dbus WirelessEnabled)" '"Bool":false' 
finish "the network panel by mouse and by keys"
