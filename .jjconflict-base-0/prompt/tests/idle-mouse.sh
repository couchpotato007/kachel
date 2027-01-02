#!/usr/bin/env bash
# The idle stages by mouse: a click on a row of the power page (a mains row and a battery row) moves its time to the next choice, and a click on the
# keep awake tile of the control center turns the keep awake of the idle stages on and off.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/fs/home/user/.config/idle"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-input.json" --fake dbus="$FAKES/idle-login.json" --fake fs="$TMP/fs"
settings_call settings open power >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
insp click surface="$W" node=#settings-rows-0 >/dev/null
insp wait >/dev/null
expect_in "a click moves the mains dim to the next choice" "$(insp find surface="$W" id=settings-rows-0-note)" "10 min"
insp click surface="$W" node=#settings-rows-4 >/dev/null
insp wait >/dev/null
expect_in "a click on a battery row moves the battery dim to the next choice" "$(insp find surface="$W" id=settings-rows-4-note)" "5 min"
settings_call settings close >/dev/null 2>&1
insp wait >/dev/null

insp click surface=bar-DP-1 node=#control-pill >/dev/null
insp wait >/dev/null
P=$(surface_of control-content)
expect_node "the control center is open" "$P" tile-keep-awake
insp click surface="$P" node=#tile-keep-awake >/dev/null
insp wait >/dev/null
expect_in "the tile turns the keep awake on" "$(insp --json state.get path=idle)" '"awake":true'
insp click surface="$P" node=#tile-keep-awake >/dev/null
insp wait >/dev/null
expect_in "a second click turns it off" "$(insp --json state.get path=idle)" '"awake":false'
stop_shell

finish "the power page and the keep awake tile work by mouse"
