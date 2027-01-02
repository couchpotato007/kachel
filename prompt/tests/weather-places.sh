#!/usr/bin/env bash
# The weather follows the place: an answer that is no forecast is shown in words where it happened, and a change of the place
# asks for the new place at once and shows its weather. The calendar also opens by a call, as the other panels do.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/config/place"
# The first place of the file answers with a broken text (the fake has an answer for it).
printf '{"place": {"name": "Bad Nenndorf", "latitude": 38.1, "longitude": -92.0}}\n' >"$TMP/config/place/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake http="$FAKES/weather-http.json"
s1=$(stage_of DP-1)

kachel call --socket "$SOCK" panels toggle calendar >/dev/null
settle
expect_text "a call opens the calendar on its monitor" "$s1" "january 2027"
expect_text "an answer that is no forecast is said in words, where the weather is" "$s1" "the answer is not a forecast"
expect_no_text "no temperature is shown for a broken answer" "$s1" "5 °C"

# The place moves to Hannover: its answer comes at once, and the words go.
printf '{"place": {"name": "Hannover", "latitude": 52.37, "longitude": 9.73}}\n' >"$TMP/config/place/settings.json"
sleep 0.5; insp clock.advance by=5000 >/dev/null; settle; sleep 0.5; insp clock.advance by=5000 >/dev/null; settle
expect_text "the new place shows its weather" "$s1" "5 °C"
expect_no_text "the words of the old answer are gone" "$s1" "the answer is not a forecast"
expect_eq "one request went to each place" "$(grep -c 'GET https://api.open-meteo.com' "$FAKE_LOG" 2>/dev/null || true)" "2"

finish "the weather follows the place"
