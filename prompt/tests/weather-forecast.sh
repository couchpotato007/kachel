#!/usr/bin/env bash
# The weather of the place under the calendar: the answer of the service (fake) shows now, as the next hours and the five days,
# in the units of the file (metric here). One request is sent for the place, and the answer is kept in its file, so opening the
# calendar again sends no request while the answer is fresh.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/config/place"
printf '{"place": {"name": "Hannover", "latitude": 52.37, "longitude": 9.73}}\n' >"$TMP/config/place/settings.json"
# The requests of the service, counted in the fake log of the run: `fake.log` does not answer for http (FINDINGS 470).
forecast_requests() { grep -c "GET https://api.open-meteo.com" "$FAKE_LOG" 2>/dev/null || true; }

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake http="$FAKES/weather-http.json"
s1=$(stage_of DP-1)

insp click surface=bar-DP-1 node=#clock-pill >/dev/null
settle

expect_text "the calendar shows the temperature of the place, in whole degrees" "$s1" "5 °C"
expect_text "the words of the code and the wind" "$s1" "overcast, 12 km/h"
expect_text "a fresh answer has no age to show" "$s1" "just now"
expect_text "the first of the five days is today" "$s1" "today"
expect_text "the days that follow are named by their weekday" "$s1" "sun"
expect_text "the hour of the answer is shown with its temperature" "$s1" "10°"
expect_text "the week number of the first row is 53, the week of 28 December" "$s1" "53"
expect_eq "one request for the place, at the opening" "$(forecast_requests)" "1"

insp click surface=bar-DP-1 node=#clock-pill >/dev/null; settle
insp click surface=bar-DP-1 node=#clock-pill >/dev/null; settle
expect_eq "opening again with a fresh answer sends no request" "$(forecast_requests)" "1"

finish "the weather of the place under the calendar"
