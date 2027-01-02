#!/usr/bin/env bash
# The sound page of the settings: the output and the input as choices with their volume and mute; each program that plays as a
# row with its name, volume, mute and, with more than one output, its output; the devices as one row that opens, with the
# profile of each card, the port of each output and the balance. Each control sets the service, and the page shows what the
# service reports. A row is a setting of the window (`settings-rows-N`), so its controls have the ids of the setting.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/sound-many.json"
insp wait >/dev/null
settings_call settings open sound >/dev/null; settle
w=$(settings_window)

# popup: the popup surface of the open list, or empty when no list is open; pkey KEY: a key to that list.
popup() { insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"'; }
pkey() { insp key surface="$P" key="$1" >/dev/null; settle; }

expect_text "the page has its output" "$w" "output"
expect_node "the output is a choice" "$w" sound.output-choice
expect_node "the output has its volume" "$w" sound.volume-level
expect_node "the input is a choice" "$w" sound.input-choice
expect_node "the first program is a row" "$w" sound.program.70-name
expect_node "the last program is a row" "$w" sound.program.81-name
expect_no_node "a recording stream is not a program" "$w" sound.program.90-name
expect_eq "twelve programs are listed" "$(insp --json find surface="$w" type=Text | grep -o '"id":"sound.program.[0-9]*-name"' | sort -u | wc -l | tr -d ' ')" "12"
expect_no_node "the cards are behind the devices row until it opens" "$w" sound.profile.30-choice
expect_node "the devices row is a fold" "$w" sound.devices-fold

insp click surface="$w" node=#sound.program.70-level-mute >/dev/null; settle
expect_in "a click on the number mutes the program" "$(fake_log audio)" '"AudioMute":{"id":70,"muted":true}'
expect_eq "the number of a muted program says so" "$(text_of "$w" sound.program.70-level-words)" "muted"
insp click surface="$w" node=#sound.program.70-level-mute >/dev/null; settle
expect_in "a second click turns the sound on" "$(fake_log audio)" '"AudioMute":{"id":70,"muted":false}'

insp click surface="$w" node=#sound.devices-fold >/dev/null; settle
expect_node "opening the devices shows the profile of the card" "$w" sound.profile.30-choice
expect_node "the port of the default output is a choice" "$w" sound.port.40-choice
expect_node "the default output has a balance" "$w" sound.balance-level
expect_text "the card is listed with its title" "$w" "Headset card"
expect_text "the balance at its middle says centre" "$w" "centre"

# A choice opens its list as a popup; Enter chooses the entry under the cursor, which starts on the entry in use.
insp click surface="$w" node=#sound.program.70-choice >/dev/null; settle
P=$(popup)
[ -z "${PICTURES:-}" ] || insp screenshot surface="$P" --out "$PICTURES/sound-device-list.png" >/dev/null
pkey Home; pkey Return
expect_in "the output of a program is chosen from its list: default" "$(fake_log audio)" '"AudioStreamDevice":{"id":70,"device":null}'

insp click surface="$w" node=#sound.profile.30-choice >/dev/null; settle
P=$(popup)
pkey Home; pkey Down; pkey Down; pkey Return
expect_in "a profile of a card is chosen, also a profile that is not available" "$(fake_log audio)" '"AudioProfile":{"card":30,"profile":2}'

insp click surface="$w" node=#sound.port.40-choice >/dev/null; settle
P=$(popup)
pkey Down; pkey Return
expect_in "a port of the default output is chosen" "$(fake_log audio)" '"AudioPort":{"id":40,"port":1}'

insp click surface="$w" node=#sound.program.70-level-mute >/dev/null; settle
[ -z "${PICTURES:-}" ] || insp screenshot surface="$w" --out "$PICTURES/sound-muted.png" >/dev/null

finish "the sound page of the settings"
