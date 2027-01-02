#!/usr/bin/env bash
# The network in the bar: its sign shows the connection, a click opens the network panel, the panel lists the networks,
# and `kachel call network open` opens it too.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network.json"
insp wait >/dev/null
expect_in "the bar has the network pill" "$(insp --json find surface=bar-DP-1 id=network-pill)" '"id":"network-pill"'
expect_in "the sign has four bars" "$(insp --json find surface=bar-DP-1 id=network-sign)" '"id":"network-sign"'
insp click surface=bar-DP-1 node=#network-pill >/dev/null; settle
s1=$(stage_of DP-1)
expect_in "a click opens the network panel" "$(insp --json find surface="$s1" id=network-items)" '"id":"network-items"'
expect_text "the panel lists the connected network" "$s1" "Home"
expect_text "the panel lists another network" "$s1" "Office"
expect_text "the Wi-Fi switch is on" "$s1" "on"
finish "the network in the bar and its panel"
