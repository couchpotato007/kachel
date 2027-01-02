#!/usr/bin/env bash
# The Bluetooth page of the settings, by keyboard: the switch of the adapter, the visibility, the search and the paired devices
# as lines with their action; Enter on the search starts it and sends BlueZ the discovery; a blocked adapter says so on its
# switch; and a refused search says why on its row.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/bluetooth.json"
insp wait >/dev/null
settings_call settings open bluetooth >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
sent() { cat "$FAKE_LOG" 2>/dev/null; }
press() { insp key surface="$W" key="$1" >/dev/null; insp wait >/dev/null; }

expect_text "the page lists the paired keyboard" "$W" "Keyboard"
expect_text "the keyboard shows its battery" "$W" "80 %"
expect_text "the connected keyboard offers to disconnect" "$W" "disconnect"
expect_node "the switch of the adapter is there" "$W" bluetooth.power-switch
expect_text "the visibility is hidden" "$W" "hidden"

# Down three times reaches the search: Enter starts the discovery on the adapter.
press Down; press Down; press Down
press Return
expect_in "Enter on the search sends the discovery to BlueZ" "$(sent)" '"method":"StartDiscovery"'
# Closing the settings ends the search: a discovery disturbs Bluetooth audio, so none runs with no page open.
settings_call settings close >/dev/null 2>&1; insp wait >/dev/null
expect_in "closing the page stops the discovery" "$(sent)" '"method":"StopDiscovery"'
stop_shell

# A blocked adapter: its switch says blocked, and the bar's module is left out.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/bluetooth-blocked.json"
insp wait >/dev/null
settings_call settings open bluetooth >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
expect_text "a blocked adapter says blocked on its switch" "$W" "blocked"
expect_no_node "a switched off adapter leaves the bar module out" bar-DP-1 bluetooth-pill
stop_shell

# A search that BlueZ refuses: the row of the search says the words.
python3 - "$FAKES/bluetooth.json" "$TMP/nosearch.json" <<'PY'
import json, sys
fake = json.load(open(sys.argv[1]))
for interfaces in fake["services"]["org.bluez"]["objects"].values():
    methods = interfaces.get("org.bluez.Adapter1", {}).get("methods", {})
    if "StartDiscovery" in methods:
        methods["StartDiscovery"] = {"error": {"name": "org.bluez.Error.Failed", "message": "the radio is busy"}}
json.dump(fake, open(sys.argv[2], "w"))
PY
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$TMP/nosearch.json"
insp wait >/dev/null
settings_call settings open bluetooth >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
press Down; press Down; press Down; press Return; settle
expect_in "a search that BlueZ refuses says why on its row" "$(insp find surface="$W" type=Text)" "could not search"
stop_shell

# A connect that BlueZ refuses: the row of the device in the panel says the words, and the state is back after six seconds.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/bluetooth-refused.json"
insp wait >/dev/null
insp click surface=bar-DP-1 node=#bluetooth-pill >/dev/null; insp wait >/dev/null
S=$(stage_of DP-1)
insp key surface="$S" key=Down >/dev/null; insp key surface="$S" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$S" key=Return >/dev/null; insp wait >/dev/null
expect_in "the refused connect is sent" "$(cat "$FAKE_LOG" 2>/dev/null)" '"method":"Connect"'
expect_text "the row says why BlueZ refused" "$S" "could not connect"
stop_shell

finish "the Bluetooth settings page: rows, discovery, a blocked adapter and a refused search"
