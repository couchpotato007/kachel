#!/usr/bin/env bash
# A paired device that BlueZ gives no name is named by its address, in the panel, on the page and in the call.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/bluetooth-noname.json"
insp wait >/dev/null
insp click surface=bar-DP-1 node=#bluetooth-pill >/dev/null; insp wait >/dev/null
expect_text "a device without a name is named by its address in the panel" "$(stage_of DP-1)" "DE:AD:BE:EF:00:01"
stop_shell

finish "a device without a name is named by its address"
