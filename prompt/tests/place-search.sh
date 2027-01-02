#!/usr/bin/env bash
# The place of the day, typed in the field of its row: a name is sent to the geocoding service only by Enter; the hits open
# under the field and the one chosen is the place; names with a letter outside ASCII and with a space are sent with their
# codes (Kachel does it) and found; coordinates are taken with no request; an answer without hits, a broken answer and no
# connection are told in words under the row.
source "$(dirname "$0")/lib.sh"
PLACE="$TMP/config/place/settings.json"
# requests: how many requests the fake of the geocoding service has had (its log is the file of --fake-log).
requests() { grep -c '^GET' "$FAKE_LOG" 2>/dev/null || echo 0; }
# place_value FIELD: the value of a field of the place file, as it is written.
place_value() { grep -oE "\"$1\": *[-0-9.]+" "$PLACE" 2>/dev/null | grep -oE '[-0-9.]+$'; }
# popup: the surface of the open hits (a popup of its own), empty when none is open.
popup() { insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"'; }
# clear N: takes N characters out of the field (the keys of the field, which has them once its row is entered).
clear() { for _ in $(seq 1 "$1"); do insp key surface="$W" key=BackSpace >/dev/null; done; }
# search NAME: Enter on the row, the name typed, Enter: the field asks the service (the field keeps the keys).
# choose_first: Enter on the first hit of the open list.
choose_first() { P=$(popup); insp key surface="$P" key=Return >/dev/null; settle; }

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/day-summer.json" \
  --fake http="$FAKES/place-http.json" --fake nightlight="$FAKES/day-nightlight.json"
settings_call settings open day >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
expect_in "no place is set at the start: the field shows its placeholder" "$(insp --json tree surface="$W")" "a town, or 52.37, 9.73"

# Typing asks nobody: the row gives the field the keys, and nothing is sent before Enter.
insp click surface="$W" node=#settings-rows-0 >/dev/null; settle
insp type surface="$W" text=Hannover >/dev/null; settle
expect_eq "typing sends no request" "$(requests)" "0"
expect_in "the typed name is in the field" "$(insp --json tree surface="$W")" "Hannover"

# Enter sends the name; the two hits open under the field, with their regions.
insp key surface="$W" key=Return >/dev/null; settle
expect_in "Enter asks the geocoding service" "$(cat "$FAKE_LOG")" "GET https://geocoding-api.open-meteo.com/v1/search?"
expect_node "the hits open under the field" "$W" day-place
expect_in "the hits open as a popup" "$(popup)" "popup-"

# Down and Enter choose the second hit, the one in the United States: it is the place, and the file keeps it.
P=$(popup)
insp key surface="$P" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$P" key=Return >/dev/null; settle
expect_eq "the chosen hit is the place, in the file of the place" "$(place_value latitude)" "38.1"
expect_in "the row shows the place by its name" "$(insp --json tree surface="$W")" "Hannover"
expect_no_text "the sent line goes with the keys" "$W" "a name is sent to open-meteo.com on enter"

# Letters outside ASCII and a space: the name goes out with its codes (the fake answers only that address) and the first hit is chosen.
insp click surface="$W" node=#settings-rows-0 >/dev/null; settle
clear 20
insp type surface="$W" text=München >/dev/null; insp key surface="$W" key=Return >/dev/null; settle
choose_first
expect_eq "München is the place" "$(place_value latitude)" "48.14"
expect_in "the row shows München" "$(insp --json tree surface="$W")" "München"

insp click surface="$W" node=#settings-rows-0 >/dev/null; settle
clear 20
insp type surface="$W" text=Ørsta >/dev/null; insp key surface="$W" key=Return >/dev/null; settle
choose_first
expect_eq "Ørsta is the place" "$(place_value latitude)" "62.19"

insp click surface="$W" node=#settings-rows-0 >/dev/null; settle
clear 20
insp type surface="$W" text="Bad Oeynhausen" >/dev/null; insp key surface="$W" key=Return >/dev/null; settle
choose_first
expect_eq "Bad Oeynhausen is the place" "$(place_value latitude)" "52.2"

# Coordinates are taken as they are, without a request.
before=$(requests)
insp click surface="$W" node=#settings-rows-0 >/dev/null; settle
clear 20
insp type surface="$W" text="52.37, 9.73" >/dev/null; insp key surface="$W" key=Return >/dev/null; settle
expect_eq "coordinates send no request" "$(requests)" "$before"
expect_eq "the coordinates are the place" "$(place_value latitude)" "52.37"

# Latitude out of its range is refused in words under the row, and the place stays.
insp click surface="$W" node=#settings-rows-0 >/dev/null; settle
clear 20
insp type surface="$W" text="95, 9.73" >/dev/null; insp key surface="$W" key=Return >/dev/null; settle
expect_text "a latitude out of range is told in words" "$W" "latitude must be -90 to 90, not 95.0"
expect_eq "and the place stays" "$(place_value latitude)" "52.37"

# An answer without hits, a broken answer and no connection are each told under the row.
for name in Nowhere Broken Offline; do
  insp click surface="$W" node=#day-place >/dev/null; settle
  clear 20
  insp type surface="$W" text="$name" >/dev/null; insp key surface="$W" key=Return >/dev/null; settle
  case $name in
    Nowhere) expect_text "no hits are told by name" "$W" "no place named Nowhere" ;;
    Broken) expect_text "a broken answer is told in words" "$W" "the search answer is not a list of places" ;;
    Offline) expect_in "no connection is told as a failed search" "$(insp find surface="$W" type=Text)" "search failed:" ;;
  esac
done

# An empty field and Enter take the place away; the row shows its placeholder again.
insp click surface="$W" node=#day-place >/dev/null; settle
clear 20
insp key surface="$W" key=Return >/dev/null; settle
expect_eq "an empty field and Enter take the place away" "$(place_value latitude)" ""
expect_in "the row shows its placeholder again" "$(insp --json tree surface="$W")" "a town, or 52.37, 9.73"

# Delete on the row takes the place away too.
insp click surface="$W" node=#settings-rows-0 >/dev/null; settle
insp type surface="$W" text="52.37, 9.73" >/dev/null; insp key surface="$W" key=Return >/dev/null; settle
expect_eq "the place is set again" "$(place_value latitude)" "52.37"
insp key surface="$W" key=Delete >/dev/null; settle
expect_eq "Delete takes the place away" "$(place_value latitude)" ""

finish "the place of the day: a name by Enter in its row, the hits, the names with codes, coordinates, and the answers in words"
