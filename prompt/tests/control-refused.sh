#!/usr/bin/env bash
# A service that refuses a change tells its words where the change was asked for, for four seconds, and then shows the
# state again: a brightness that logind refuses, and flight mode whose Bluetooth radio refuses, which goes back to off.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/control-dbus-refused.json" \
  --fake audio="$FAKES/audio.json" --fake brightness="$FAKES/control-brightness-refused.json" --fake nightlight="$FAKES/control-nightlight.json"
insp click surface=bar-DP-1 node=#control-pill >/dev/null
insp wait >/dev/null
s1=$(stage_of DP-1)

# The brightness: a key asks, logind refuses, and the readout says why until the refusal is over.
for i in 1 2 3 4 5; do insp key surface="$s1" key=Down >/dev/null; done; settle
insp key surface="$s1" key=Right >/dev/null; settle
expect_in "the brightness readout says the refusal" "$(insp find surface="$s1" type=Text)" 'text="logind refused: busy"'
expect_no_text "the refused level is not shown" "$s1" "brightness 45 %"
insp clock.advance by=4000 >/dev/null 2>&1
wait_until sh -c "insp find surface='$s1' type=Text | grep -qF 'text=\"brightness 40 %\"'"
expect_text "the readout shows the level again after four seconds" "$s1" "brightness 40 %"

# Flight mode: the Bluetooth radio refuses, so the tile goes back to off and shows the words.
insp click surface="$s1" node=#tile-flight >/dev/null; settle
expect_in "the flight record is back to off after the refusal" "$(insp --json state.get path=control)" '"on":false'
expect_in "the refused radio's words are on the tile" "$(insp find surface="$s1" type=Text)" 'text="could not switch off"'

# logind refuses the inhibitor; the tile stays off and says why.
insp click surface="$s1" node=#tile-keep-awake >/dev/null; settle
expect_in "a refused inhibitor does not turn keep awake on" "$(insp --json state.get path=control)" '"keep_awake":false'
expect_in "the keep-awake tile says why logind refused" "$(insp find surface="$s1" type=Text)" 'text="inhibiting idle is denied"'

finish "a refused change is told in words"
