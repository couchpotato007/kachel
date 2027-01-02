#!/usr/bin/env bash
# The sound page by keyboard alone, with the keys of the window: Down and Up move over the rows, Left and Right change the level
# of a row (the volume of the output, of a program, the balance), Enter opens a choice or a fold and chooses in its list, and
# `m` mutes the focused program while `o` opens its output choice. Escape goes back to the pages. The page has no keys of its own.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/sound-many.json"
insp wait >/dev/null
settings_call settings open sound >/dev/null; settle
w=$(settings_window)

key() { insp key surface="$w" key="$1" >/dev/null; settle; }
log() { fake_log audio; }

key Tab
key Down
key Right
expect_in "Right raises the volume of the output by 5 %" "$(log)" '"AudioVolume":{"id":40,"volume":0.45'

for i in 1 2 3; do key Down; done
key Right
expect_in "Right raises the volume of the first program by 5 %" "$(log)" '"AudioVolume":{"id":70,"volume":0.55'

key m
expect_in "m mutes the focused program" "$(log)" '"AudioMute":{"id":70,"muted":true}'

key o
P=$(insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"')
insp key surface="$P" key=Home >/dev/null; settle
insp key surface="$P" key=Return >/dev/null; settle
expect_in "o opens the output choice of the program, whose list Enter chooses" "$(log)" '"AudioStreamDevice":{"id":70,"device":null}'

key Home
for i in $(seq 1 60); do key Down; done
key Return
expect_in "Enter on the devices row opens it" "$(insp --json tree surface="$w")" 'sound.profile.30-choice'

finish "the sound page by keyboard"
