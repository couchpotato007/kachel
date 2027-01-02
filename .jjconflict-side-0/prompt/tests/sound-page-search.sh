#!/usr/bin/env bash
# The search of the settings finds the sound page by its words: "balance" goes to the page, and its keys work there.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/sound-many.json"
insp wait >/dev/null
settings_call settings open look >/dev/null; settle
w=$(settings_window)

insp key surface="$w" key=slash >/dev/null; settle
insp type surface="$w" text=balance >/dev/null; settle
expect_text "the search lists the balance of the sound page" "$w" "balance"
insp key surface="$w" key=Return >/dev/null; settle
expect_node "Enter opens the sound page" "$w" sound-balance
insp key surface="$w" key=Right >/dev/null; settle
expect_in "the keys work on the page after the search" "$(fake_log audio)" '"AudioVolume":{"id":70'

finish "the search finds the sound page"
