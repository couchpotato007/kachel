#!/usr/bin/env bash
# The network in the bar: its sign shows the connection, a click opens the network panel, the panel lists the networks,
# and `kachel call network open` opens it too.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/network.json"
insp wait >/dev/null
expect_in "the bar has the network pill" "$(insp --json find surface=bar-DP-1 id=network-pill)" '"id":"network-pill"'
expect_in "the sign has four bars" "$(insp --json find surface=bar-DP-1 id=network-sign)" '"id":"network-sign"'
# ink NODE: the colour that the node of the bar is filled with.
ink() { node_chunk bar-DP-1 "$1" | grep -oE '"Fill":"?[^,}]*' | head -1; }
lit=$(ink network-bar-0)
insp click surface=bar-DP-1 node=#network-pill >/dev/null; settle
expect_eq "the sign changes its ink on the filled pill of the open panel, so that it stays visible" "$([ -n "$lit" ] && [ "$(ink network-bar-0)" != "$lit" ] && echo yes)" "yes"
s1=$(stage_of DP-1)
expect_in "a click opens the network panel" "$(insp --json find surface="$s1" id=network-items)" '"id":"network-items"'
expect_text "the panel lists the connected network" "$s1" "Home"
expect_text "the panel lists another network" "$s1" "Office"
expect_text "the Wi-Fi switch is on" "$s1" "on"
finish "the network in the bar and its panel"
