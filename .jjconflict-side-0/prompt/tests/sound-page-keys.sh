#!/usr/bin/env bash
# The sound page by keyboard alone: Tab takes the keys into the page, Up and Down move over its items (the volume, the mute
# and the output of each program, the profiles of the cards, the ports of the default output, the balance), Left and Right
# change a volume or the balance, Enter chooses a mute, an output, a profile or a port. Escape goes back to the pages. The
# search finds the page by its words and opens it.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/sound-many.json"
insp wait >/dev/null
settings_call settings open sound >/dev/null; settle
w=$(settings_window)

key() { insp key surface="$w" key="$1" >/dev/null; settle; }
log() { fake_log audio; }

key Tab
key Right
expect_in "Right raises the volume of the first program by 5 %" "$(log)" '"AudioVolume":{"id":70,"volume":0.55'

key Down
key Return
expect_in "Enter on the mute of the program mutes it" "$(log)" '"AudioMute":{"id":70,"muted":true}'

key Down
key Return
expect_in "Enter on the output of the program chooses the next output" "$(log)" '"AudioStreamDevice":{"id":70,"device":null}'

key Home
for i in $(seq 1 38); do key Down; done
key Return
expect_in "Enter on a profile of the card chooses it, also one that is not available" "$(log)" '"AudioProfile":{"card":30,"profile":2}'

key End
before=$(log | wc -l | tr -d ' ')
key Left
expect_eq "Left changes the balance of the default output" "$(( $(log | wc -l | tr -d ' ') - before ))" "1"


finish "the sound page by keyboard"
