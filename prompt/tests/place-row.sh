#!/usr/bin/env bash
# The place is one row at the top of the page of the day: its field is the row's control, its hits open under the field, Escape
# closes the hits first and then gives the keys back to the page, the line about the service is there only while the field has
# the keys, the searching and not-found notes stand under the row, and the page has nothing below its rows.
source "$(dirname "$0")/lib.sh"
PLACE="$TMP/config/place/settings.json"
place_value() { grep -oE "\"$1\": *[-0-9.]+" "$PLACE" 2>/dev/null | grep -oE '[-0-9.]+$'; }
popup() { insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"'; }
tree() { insp --json tree surface="$W"; }
SENT="a name is sent to open-meteo.com on enter"
PLACEHOLDER="a town, or 52.37, 9.73"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/day-summer.json" \
  --fake http="$FAKES/place-http.json" --fake nightlight="$FAKES/day-nightlight.json"
settings_call settings open day >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)

# The place is the first row, its field is a control of that row, and the page has no remove button and nothing below its rows.
expect_node "the place is the first row" "$W" day.place-name
expect_node "its value is in the row" "$W" day-place-value
expect_no_node "there is no remove button" "$W" day-remove
expect_no_text "nothing under the rows says to remove the place" "$W" "remove the place"
expect_no_text "the line about the service is not shown at rest" "$W" "$SENT"
expect_in "the field shows its placeholder while no place is set" "$(tree)" "$PLACEHOLDER"

# A click on the row gives the field the keys: the line about the service shows, and the typed name is in the field.
insp click surface="$W" node=#settings-rows-0 >/dev/null; settle
expect_text "the line about the service shows while the field has the keys" "$W" "$SENT"
insp type surface="$W" text=Hannover >/dev/null; settle
expect_in "the typed name is in the field" "$(tree)" "Hannover"

# Escape with no hits open gives the keys back to the page: the line goes, and the field shows its placeholder (no place is chosen).
insp key surface="$W" key=Escape >/dev/null; settle
expect_no_text "Escape gives the keys back to the page" "$W" "$SENT"
expect_in "no place is chosen, so the field shows its placeholder" "$(tree)" "$PLACEHOLDER"

# A search: the hits open under the field; Escape closes them first and the field keeps the keys.
insp click surface="$W" node=#settings-rows-0 >/dev/null; settle
insp type surface="$W" text=Hannover >/dev/null; insp key surface="$W" key=Return >/dev/null; settle
expect_in "the hits open under the field" "$(popup)" "popup-"
insp key surface="$W" key=Escape >/dev/null; settle
expect_eq "Escape closes the hits" "$(popup)" ""
expect_text "the line about the service stays while the field has the keys" "$W" "$SENT"
expect_eq "no place has been chosen" "$(place_value latitude)" ""

# A search that finds nothing is a dim note under the row, and the field keeps the keys.
insp click surface="$W" node=#day-place >/dev/null; settle
for _ in $(seq 1 8); do insp key surface="$W" key=BackSpace >/dev/null; done
insp type surface="$W" text=Nowhere >/dev/null; insp key surface="$W" key=Return >/dev/null; settle
expect_text "the not-found note stands under the row" "$W" "no place named Nowhere"
expect_node "the row keeps its place under the note" "$W" day.place-name

# Escape with no hits open: the keys go back to the page, the line about the service goes, and the note stays.
insp key surface="$W" key=Escape >/dev/null; settle
expect_no_text "the line about the service goes with the keys" "$W" "$SENT"
expect_text "the note stays under the row" "$W" "no place named Nowhere"

# One Enter on the focused row gives the keys to the field, and so does a click on the value itself.
insp key surface="$W" key=Return >/dev/null; settle
insp type surface="$W" text=Hann >/dev/null; settle
expect_in "one Enter on the row gives the field the keys" "$(tree)" "Hann"
insp key surface="$W" key=Escape >/dev/null; settle
expect_node "Escape leaves the field and the window stays" "$W" day-place-value
insp click surface="$W" node=#day-place-value >/dev/null; settle
insp type surface="$W" text=Ulm >/dev/null; settle
expect_in "a click on the value gives the field the keys" "$(tree)" "Ulm"

finish "the place of the day is one row: its field, its hits, the keys of the field, and the notes under the row"
