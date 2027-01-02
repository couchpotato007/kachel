#!/usr/bin/env bash
# The idle stages by mouse: a click on a time of the power page (a mains row and a battery row) opens its dropdown, a click on
# an entry chooses it, and a click on the keep awake tile of the control center turns the keep awake of the idle stages on and off.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/fs/home/user/.config/idle"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-input.json" --fake dbus="$FAKES/idle-login.json" --fake fs="$TMP/fs"
settings_call settings open power >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
popup() { insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"'; }
insp click surface="$W" node=#power.mains.dim-choice >/dev/null
insp wait >/dev/null
P=$(popup)
expect_eq "a click on the mains dim opens its dropdown" "$([ -n "$P" ] && echo yes)" "yes"
insp key surface="$P" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$P" key=Return >/dev/null; insp wait >/dev/null
expect_in "a click chooses the next time: the mains dim is 10 min" "$(insp find surface="$W" type=Text)" "10 min"
insp click surface="$W" node=#power.battery.dim-choice >/dev/null
insp wait >/dev/null
P=$(popup)
insp key surface="$P" key=Home >/dev/null; insp wait >/dev/null
insp key surface="$P" key=Return >/dev/null; insp wait >/dev/null
expect_in "the battery dim goes to never from its dropdown" "$(insp find surface="$W" type=Text)" "never"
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
