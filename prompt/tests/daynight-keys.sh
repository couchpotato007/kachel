#!/usr/bin/env bash
# The place of the day by the keyboard alone: Enter on the row of the place gives the keys to its field; a name is sent by Enter
# (nothing before), the hits open, and Down and Enter choose one. Without the night light's protocol the page has no section for it.
source "$(dirname "$0")/lib.sh"
PLACE="$TMP/config/place/settings.json"
requests() { grep -c '^GET' "$FAKE_LOG" 2>/dev/null || echo 0; }

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/day-summer.json" \
  --fake http="$FAKES/place-http.json" --fake nightlight="$FAKES/day-nightlight.json"
settings_call settings open day >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
insp key surface="$W" key=Return >/dev/null; insp wait >/dev/null
insp type surface="$W" text=Hannover >/dev/null; settle
expect_eq "typing by keys sends no request" "$(requests)" "0"
insp key surface="$W" key=Return >/dev/null; settle
expect_eq "Enter sends the name once" "$(requests)" "1"
expect_in "the hits open under the field" "$(insp --json tree | grep -oE '"popup-[0-9]+"')" "popup-"
P=$(insp --json tree | grep -oE '"popup-[0-9]+"' | head -1 | tr -d '"')
insp key surface="$P" key=Down >/dev/null; insp wait >/dev/null
insp key surface="$P" key=Return >/dev/null; settle
expect_in "Down and Enter choose the second hit" "$(cat "$PLACE" 2>/dev/null)" '"latitude":38.1'
stop_shell

# Without the night light's protocol there is no section for it, and the other sections stay.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/day-summer.json"
settings_call settings open day >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
expect_no_text "no night light section without its protocol" "$W" "night light"
expect_text "the light and dark section stays" "$W" "light and dark"
expect_text "the place stays" "$W" "place"
stop_shell

finish "the place of the day and the page without the night light, by keyboard"
