#!/usr/bin/env bash
# The Bluetooth module of the bar and its panel: the module shows when an adapter is on, the panel lists the paired devices
# with their kind and battery, the arrows move over them, Enter connects or disconnects the chosen one, the call
# `bluetooth connect NAME` connects a device by its name, and the › of the tile opens the panel. Without an adapter the module is left out.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/bluetooth.json"
insp wait >/dev/null
s1=$(stage_of DP-1)

expect_node "the bar shows the Bluetooth module while the adapter is on" bar-DP-1 bluetooth-pill
insp click surface=bar-DP-1 node=#bluetooth-pill >/dev/null
insp wait >/dev/null
expect_text "the keyboard row shows its kind and its battery" "$s1" "keyboard · 80 %"
expect_text "the paired headphones are listed with their kind" "$s1" "headphones"
# The switch is the first row of the list, as the Wi-Fi switch is in the network panel: a row of the same height, the
# cursor pill of the list, and no box of its own.
expect_node "the switch is the first row of the list" "$s1" bluetooth-list-0
expect_no_node "the switch has no box of its own" "$s1" bluetooth-switch
expect_num "the switch row is as high as a row of the list" "$(bounds_of "$s1" bluetooth-list-0 | awk '{print $4}')" 32
# The rows are as wide as the content of the panel: the panel is 340 px less the padding of 14 px on both sides.
expect_num "the rows are as wide as the content" "$(bounds_of "$s1" bluetooth-list-0 | awk '{print $3}')" 312
press() { insp key surface="$s1" key="$1" "${@:2}"; }
sent() { cat "$FAKE_LOG" 2>/dev/null; }

# The focus starts on the switch; Down moves to the keyboard, which is connected: Enter disconnects it.
press Down >/dev/null
press Return >/dev/null
expect_in "Enter on a connected device sends Disconnect" "$(sent)" '"method":"Disconnect"'

# Down again reaches the headphones: Enter connects them.
press Down >/dev/null; press Return >/dev/null
expect_in "Enter on a disconnected device sends Connect" "$(sent)" '"method":"Connect"'

# The call connects a device by its name.
settings_call bluetooth connect Headphones >/dev/null 2>&1
expect_in "the call connects the named device" "$(sent)" '"method":"Connect"'

# The control center has a Bluetooth tile that names the connected device; it is the fifth tile, after do not disturb.
insp click surface=bar-DP-1 node=#control-pill >/dev/null
insp wait >/dev/null
s2=$(stage_of DP-1)
expect_node "the control center has the Bluetooth tile" "$s2" tile-bluetooth
expect_text "the tile names the connected keyboard" "$s2" "Keyboard"
insp click surface="$s2" node=#tile-bluetooth-more >/dev/null; insp wait >/dev/null
expect_in "the › of the Bluetooth tile opens the Bluetooth panel" "$(insp --json find id=bluetooth-panel)" '"id":"bluetooth-panel"'
stop_shell

# Without an adapter the module is left out, and so is the tile.
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/no-services.json"
insp wait >/dev/null
expect_no_node "without an adapter the bar has no Bluetooth module" bar-DP-1 bluetooth-pill
insp click surface=bar-DP-1 node=#control-pill >/dev/null
insp wait >/dev/null
expect_no_node "without an adapter the control center has no Bluetooth tile" "$(stage_of DP-1)" tile-bluetooth
expect_in "the toggle call says there is no adapter, in words" "$(settings_call bluetooth toggle 2>&1)" "no Bluetooth adapter"

finish "the Bluetooth module, its panel, its keys and its tile"
