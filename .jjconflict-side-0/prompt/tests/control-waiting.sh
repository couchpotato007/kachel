#!/usr/bin/env bash
# Flight mode while its switch waits: the switch counts as pending (the tile is half filled), and a second press does
# nothing until the answer comes. Bluetooth here never answers, so the switch stays pending.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/control-dbus-hang.json" \
  --fake audio="$FAKES/audio.json" --fake brightness="$FAKES/control-brightness.json" --fake nightlight="$FAKES/control-nightlight.json"
insp click surface=bar-DP-1 node=#control-pill >/dev/null
insp wait >/dev/null
s1=$(stage_of DP-1)

insp click surface="$s1" node=#tile-flight >/dev/null; settle
expect_in "the switch of Bluetooth is pending" "$(insp --json state.get path=control)" '"pending":1'
expect_in "Wi-Fi is switched off" "$(fake_log dbus WirelessEnabled)" '"Bool":false'
insp click surface="$s1" node=#tile-flight >/dev/null; settle
expect_in "a second press waits for the answer" "$(insp --json state.get path=control)" '"pending":1'
expect_eq "a second press sends no second switch" "$(fake_log dbus 'WirelessEnabled' | grep -c Set)" "1"

finish "flight mode waits for its switches"
