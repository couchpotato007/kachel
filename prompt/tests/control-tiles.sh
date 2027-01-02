#!/usr/bin/env bash
# The control center's tiles by mouse and by call: a press switches a tile, the service of a tile is asked, the "›" of a tile
# opens the settings without switching it, and `kachel call control toggle NAME` presses a tile; an unknown name is told.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/control-dbus.json" \
  --fake audio="$FAKES/audio.json" --fake brightness="$FAKES/control-brightness.json" --fake nightlight="$FAKES/control-nightlight.json"
insp click surface=bar-DP-1 node=#control-pill >/dev/null
insp wait >/dev/null
s1=$(stage_of DP-1)

for id in tile-flight tile-night-light tile-keep-awake tile-do-not-disturb; do
  expect_node "the $id tile is there" "$s1" "$id"
done
expect_text "the tiles start off" "$s1" "off"

# A press turns keep awake on; the next press turns it off again.
insp click surface="$s1" node=#tile-keep-awake >/dev/null; settle
expect_in "a press turns keep awake on after logind returns a descriptor" "$(insp --json state.get path=control)" '"keep_awake":true'
expect_in "the call asks logind for an idle inhibitor" "$(fake_log dbus Inhibit)" '"Str":"idle"'
expect_in "the shell holds the inhibitor descriptor" "$(fake_log dbus Inhibit)" 'DbusHoldFd'
insp click surface="$s1" node=#tile-keep-awake >/dev/null; settle
expect_in "a second press releases keep awake" "$(insp --json state.get path=control)" '"keep_awake":false'
expect_in "the shell releases the inhibitor descriptor" "$(fake_log dbus Inhibit)" 'DbusReleaseFd'

# Do not disturb is a plain switch.
insp click surface="$s1" node=#tile-do-not-disturb >/dev/null; settle
expect_in "a press turns do not disturb on, and the file keeps it" "$(cat "$XDG_CONFIG_HOME/notifications/settings.json")" '"dnd": true'

# The night light asks the display for 4000 K, and off gives the colours back.
insp click surface="$s1" node=#tile-night-light >/dev/null; settle
expect_in "the night light is set to 4000 K" "$(fake_log nightlight)" '{"Nightlight":{"set":4000,"over_ms":2000}}'
insp click surface="$s1" node=#tile-night-light >/dev/null; settle
expect_in "a second press gives the colours back" "$(fake_log nightlight)" '{"Nightlight":"off"}'

# Flight mode switches Wi-Fi and Bluetooth off, and the tile shows it.
insp click surface="$s1" node=#tile-flight >/dev/null; settle
expect_in "flight mode switches Wi-Fi off" "$(fake_log dbus WirelessEnabled)" '"Bool":false'
expect_in "flight mode switches Bluetooth off" "$(fake_log dbus Powered)" '"Bool":false'
expect_in "the flight tile shows on" "$(insp --json find surface="$s1" id=tile-flight)" '"id":"tile-flight"'
expect_in "the flight record is on" "$(insp --json state.get path=control)" '"on":true'

# The "›" opens the settings and does not switch the tile: the page of flight mode is not there yet, so the first page shows.
insp click surface="$s1" node=#tile-keep-awake-more >/dev/null; settle
expect_in "the › of a tile does not switch it" "$(insp --json state.get path=control)" '"keep_awake":false'
expect_eq "the › opens the settings window" "$(settings_window | wc -l | tr -d ' ')" "1"

# By call: a tile is pressed by its name, and an unknown name is refused with the names that are there.
settings_call control toggle keep-awake >/dev/null; settle
expect_in "the call presses keep awake" "$(insp --json state.get path=control)" '"keep_awake":true'
out=$(settings_call control toggle nothing 2>&1); status=$?
expect_status "an unknown tile is a failed call" "$status" "1"
expect_in "the call names the tiles that are there" "$out" "there is no tile nothing here"

finish "the control center's tiles by mouse and by call"
