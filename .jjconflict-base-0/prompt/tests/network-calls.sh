#!/usr/bin/env bash
# The network by call: `kachel call network toggle|open|connect NAME`, each answering an error in words when it cannot act; and
# the Wi-Fi tile of the control center: a press switches the radio, and its "›" opens the network panel.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network.json" --fake-log="$FAKE_LOG"
insp wait >/dev/null

settings_call network toggle >/dev/null; settle
expect_in "the call switches the radio off" "$(fake_log dbus WirelessEnabled)" '"Bool":false'

settings_call network open >/dev/null; settle
expect_in "the call opens the network panel" "$(insp --json find id=network-items)" '"id":"network-items"'

settings_call network connect Cafe >/dev/null; settle
expect_in "the call connects a saved network in range" "$(fake_log dbus ActivateConnection)" 'ActivateConnection'

settings_call network connect Home >/dev/null; settle
expect_not_in "a call for the network that is connected leaves it connected" "$(cat "$FAKE_LOG")" '"Disconnect"'

out=$(settings_call network connect Nothing 2>&1); status=$?
expect_status "a call for a network out of range fails" "$status" "1"
expect_in "the call says which network is not in range" "$out" "there is no network Nothing in range here"

# The Wi-Fi tile: a press switches the radio, and the "›" opens the network panel.
insp click surface=bar-DP-1 node=#control-pill >/dev/null; settle
c1=$(surface_of tile-wifi)
expect_in "the control center has a Wi-Fi tile" "$(insp --json find id=tile-wifi)" '"id":"tile-wifi"'
insp click surface="$c1" node=#tile-wifi >/dev/null; settle
expect_in "a press on the Wi-Fi tile switches the radio" "$(fake_log dbus WirelessEnabled)" '"Bool":false'
insp click surface="$c1" node=#tile-wifi-more >/dev/null; settle
expect_in "the › of the Wi-Fi tile opens the network panel" "$(insp --json find id=network-items)" '"id":"network-items"'
finish "the network by call and the Wi-Fi tile"
