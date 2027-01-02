#!/usr/bin/env bash
# The place of the day: a name is sent to the geocoding service only by Enter; the hits open as a list and the one chosen is the
# place; coordinates are taken with no request; an answer without hits, a broken answer and no connection are told in words.
source "$(dirname "$0")/lib.sh"
PLACE="$TMP/config/place/settings.json"
# requests: how many requests the fake of the geocoding service has had (its log is the file of --fake-log).
requests() { grep -c '^GET' "$FAKE_LOG" 2>/dev/null || echo 0; }
# place_value FIELD: the value of a field of the place file, as it is written.
place_value() { grep -oE "\"$1\": *[-0-9.]+" "$PLACE" 2>/dev/null | grep -oE '[-0-9.]+$'; }

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/day-summer.json" \
  --fake http="$FAKES/place-http.json" --fake nightlight="$FAKES/day-nightlight.json"
settings_call settings open day >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
expect_node "the page of the day opens" "$W" day-place
expect_text "no place is set at the start" "$W" "none"

# Typing asks nobody: no request is made before Enter.
insp click surface="$W" node=#day-place >/dev/null; insp wait >/dev/null
insp type surface="$W" text=Hannover >/dev/null; settle
expect_eq "typing sends no request" "$(requests)" "0"

# Enter sends the name, and the two hits open as a list with their regions.
insp key surface="$W" key=Return >/dev/null; settle
# The fake's log shows the address without its query; the query is right when the fake answers it (the hits below).
expect_in "Enter asks the geocoding service" "$(cat "$FAKE_LOG")" "GET https://geocoding-api.open-meteo.com/v1/search?"
expect_in "the hits open as a list" "$(insp find surface="$W" id=day-hits-count)" "2 found"

# Down and Enter choose the second hit, the one in the United States: it is the place, and the file keeps it.
P=$(insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"')
insp key surface="$P" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$P" key=Return >/dev/null; settle
expect_eq "the chosen hit is the place, in the file of the place" "$(place_value latitude)" "38.1"
expect_text "the page shows the place by its name" "$W" "Hannover"
expect_node "the remove press is there" "$W" day-remove
expect_no_node "the hits are closed after the choice" "$W" day-hits

# Coordinates are taken as they are, without a request.
before=$(requests)
insp click surface="$W" node=#day-place >/dev/null; insp wait >/dev/null
for _ in $(seq 1 12); do insp key surface="$W" key=BackSpace >/dev/null; done
insp type surface="$W" text="52.37, 9.73" >/dev/null; insp key surface="$W" key=Return >/dev/null; settle
expect_eq "coordinates send no request" "$(requests)" "$before"
expect_eq "the coordinates are the place" "$(place_value latitude)" "52.37"

# Latitude out of its range is refused in words, and the place stays.
for _ in $(seq 1 12); do insp key surface="$W" key=BackSpace >/dev/null; done
insp type surface="$W" text="95, 9.73" >/dev/null; insp key surface="$W" key=Return >/dev/null; settle
expect_text "a latitude out of range is told in words" "$W" "latitude must be -90 to 90, not 95.0"
expect_eq "and the place stays" "$(place_value latitude)" "52.37"

# An answer without hits, a broken answer and no connection are each told where the search was made.
for name in Nowhere Broken Offline; do
  for _ in $(seq 1 12); do insp key surface="$W" key=BackSpace >/dev/null; done
  insp type surface="$W" text="$name" >/dev/null; insp key surface="$W" key=Return >/dev/null; settle
  case $name in
    Nowhere) expect_text "no hits are told by name" "$W" "no place named Nowhere" ;;
    Broken) expect_text "a broken answer is told in words" "$W" "the search answer is not a list of places" ;;
    Offline) expect_in "no connection is told as a failed search" "$(insp find surface="$W" id=day-note)" "search failed:" ;;
  esac
done

# Remove takes the place away.
insp click surface="$W" node=#day-remove >/dev/null; settle
expect_no_node "the remove press goes with the place" "$W" day-remove
expect_text "the row shows none again" "$W" "none"

finish "the place of the day: a name by Enter, coordinates, and the answers in words"
