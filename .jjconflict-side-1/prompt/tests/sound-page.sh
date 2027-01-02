#!/usr/bin/env bash
# The sound page of the settings: the programs that play (12 of them, names of 60 characters, a recording one left out)
# with their mute, their volume up to 150 % and their output; the cards with their profiles, the ports of the default output
# and its balance. Each control sets the service, and the page shows what the service reports.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/sound-many.json"
insp wait >/dev/null
settings_call settings open sound >/dev/null; settle
w=$(settings_window)

expect_text "the page has its programs" "$w" "programs"
expect_node "the first program is listed" "$w" sound-program-70
expect_node "the last program is listed" "$w" sound-program-81
expect_no_node "a recording stream is not a program" "$w" sound-program-90
expect_eq "twelve programs are listed" "$(insp --json find surface="$w" type=Text | grep -o '"id":"sound-program-[0-9]*"' | sort -u | wc -l | tr -d ' ')" "12"

insp click surface="$w" node=#sound-mute-70 >/dev/null; settle
expect_in "the mute of a program is set" "$(fake_log audio)" '"AudioMute":{"id":70,"muted":true}'

insp scroll surface="$w" node=#sound-volume-70 dy=-48 >/dev/null; settle
expect_in "the volume of a program goes up by 5 % of the 150 % range" "$(fake_log audio)" '"AudioVolume":{"id":70,"volume":0.575'

insp click surface="$w" node=#sound-output-70 >/dev/null; settle
expect_in "the output of a program is chosen by a click" "$(fake_log audio)" '"AudioStreamDevice":{"id":70,"device":null}'

expect_text "the card is listed with its title" "$w" "Headset card"
insp click surface="$w" node=#sound-profile-30-2 >/dev/null; settle
expect_in "a profile of a card is chosen, also a profile that is not available" "$(fake_log audio)" '"AudioProfile":{"card":30,"profile":2}'

insp click surface="$w" node=#sound-port-1 >/dev/null; settle
expect_in "a port of the default output is chosen" "$(fake_log audio)" '"AudioPort":{"id":40,"port":1}'

expect_node "the default output has a balance" "$w" sound-balance
# The balance has its name over the slider, and the place of the balance in words (centre, or left or right by a share).
expect_text "the balance has its name" "$w" "balance"
expect_text "the balance at its middle says centre" "$w" "centre"

finish "the sound page of the settings"
