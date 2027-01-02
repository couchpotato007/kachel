#!/usr/bin/env bash
# The control center by keyboard alone: the arrows and Tab move the focus over the tiles, the sliders and the profiles,
# Left and Right move across a row of tiles and of profiles and change a slider, Enter and Space press, and `m` opens the
# settings of a tile.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/control-dbus.json" \
  --fake audio="$FAKES/audio.json" --fake brightness="$FAKES/control-brightness.json" --fake nightlight="$FAKES/control-nightlight.json"
insp click surface=bar-DP-1 node=#control-pill >/dev/null
insp wait >/dev/null
s1=$(stage_of DP-1)
press() { insp key surface="$s1" key="$1" "${@:2}" >/dev/null; settle; }
focus() { insp --json state.get path=control | grep -oE '"focus":[0-9]+' | grep -oE '[0-9]+$'; }

# Items: 0 to 5 the tiles (two in a row; the Wi-Fi tile is 1, the Bluetooth tile is the last, 5), 6 the volume, 7 the brightness,
# 8 to 10 the profiles, 11 the row that opens the settings.
expect_eq "the focus starts on the first tile" "$(focus)" "0"
press Right
expect_eq "Right moves to the second tile of the row" "$(focus)" "1"
press Right
expect_eq "Right stops at the end of the row" "$(focus)" "1"
press Down
expect_eq "Down moves to the next item, the third tile" "$(focus)" "2"
press Left
expect_eq "Left stops at the start of the row" "$(focus)" "2"
# The fourth tile is the keep awake of the idle package: Space turns it on, Enter turns it off again.
press Right
press space
expect_in "Space turns the keep awake on" "$(insp --json state.get path=idle)" '"awake":true'
press Return
expect_in "Enter turns it off again" "$(insp --json state.get path=idle)" '"awake":false'
press Down
press space
expect_in "Space turns do not disturb on, and the file keeps it" "$(cat "$XDG_CONFIG_HOME/notifications/settings.json")" '"dnd": true'
press Home
expect_eq "Home goes to the first item" "$(focus)" "0"
press End
expect_eq "End goes to the last item, the settings" "$(focus)" "11"
press Left
expect_eq "the settings are alone in their row" "$(focus)" "11"
press Up
expect_eq "Up moves to the third profile" "$(focus)" "10"
press Left; press Left
expect_eq "Left moves across the profiles" "$(focus)" "8"
press Left
expect_eq "Left stops at the first profile" "$(focus)" "8"
press Return
expect_in "Enter chooses the first profile" "$(fake_log dbus ActiveProfile)" '"Str":"power-saver"'

# The sliders: Up from the first profile reaches the brightness, Right raises it by a step, and the volume takes the keys too.
press Up
expect_eq "Up moves to the brightness" "$(focus)" "7"
press Right
expect_in "Right raises the brightness by 5 %" "$(fake_log brightness)" '"level":450'
press Up
expect_eq "Up moves to the volume" "$(focus)" "6"
press l
expect_in "l raises the volume by 5 %" "$(fake_log audio)" '"volume":0.45'
press h; press h
expect_in "h lowers the volume" "$(fake_log audio)" '"volume":0.35'

# `m` on a slider does nothing; on a tile it opens its settings.
press m
expect_eq "m on a slider does not open the settings" "$(settings_window | wc -l | tr -d ' ')" "0"
press Home
press m
expect_eq "m on a tile opens the settings" "$(settings_window | wc -l | tr -d ' ')" "1"
settings_call settings close >/dev/null 2>&1; settle
expect_eq "the settings are closed again" "$(settings_window | wc -l | tr -d ' ')" "0"
[ -n "$(bounds_of "$s1" control-settings)" ] || { insp click surface=bar-DP-1 node=#control-pill >/dev/null; settle; }
press End; press Return
expect_eq "Enter on the last item opens the settings" "$(settings_window | wc -l | tr -d ' ')" "1"

finish "the control center by keyboard alone"
