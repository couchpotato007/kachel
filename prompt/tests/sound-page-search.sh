#!/usr/bin/env bash
# The search of the settings finds the sound page by its words: "balance" finds the devices row, which is on the page closed;
# Enter goes to the page with the row in focus, and Enter on the row opens it. A search result in a closed row does not open it
# by itself (finding 376): the row is found, and it is opened by Enter.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" --fake audio="$FAKES/sound-many.json"
insp wait >/dev/null
settings_call settings open look >/dev/null; settle
w=$(settings_window)

insp key surface="$w" key=slash >/dev/null; settle
insp type surface="$w" text=balance >/dev/null; settle
expect_text "the search lists the devices row, where the balance is" "$w" "devices"
insp key surface="$w" key=Return >/dev/null; settle
expect_node "Enter opens the sound page: its devices row is there, closed" "$w" sound.devices-fold
expect_no_node "the balance is not on the page while the row is closed" "$w" sound.balance-level
insp key surface="$w" key=Return >/dev/null; settle
expect_node "Enter on the row opens it, and the balance is on the page" "$w" sound.balance-level

finish "the search finds the sound page"
