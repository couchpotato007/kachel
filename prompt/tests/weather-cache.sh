#!/usr/bin/env bash
# Without a network the last answer of the place is shown with its age, and the words say why there is no new one. The units
# of the file are imperial here: the temperature in °F and the wind in mph, converted from the metric answer.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/config/place" "$TMP/config/weather" "$TMP/config/weather-cache"
printf '{"place": {"name": "Hannover", "latitude": 52.37, "longitude": 9.73}}\n' >"$TMP/config/place/settings.json"
printf '{"system": "imperial"}\n' >"$TMP/config/weather/settings.json"
# The answer of the file was kept three hours ago, for the same place.
now=$(date -u -d 2027-01-02T14:32:00Z +%s)
python3 -I -c 'import json, sys; print(json.dumps({"at": int(sys.argv[1]) - 10800, "spot": "52.37,9.73", "body": open(sys.argv[2]).read()}))' \
  "$now" "$FAKES/weather/forecast.json" >"$TMP/config/weather-cache/settings.json"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake http="$FAKES/weather-offline.json"
s1=$(stage_of DP-1)
insp click surface=bar-DP-1 node=#clock-pill >/dev/null
settle

expect_text "the temperature of the file, in degrees Fahrenheit" "$s1" "40 °F"
expect_text "the wind, in miles per hour, with the words of the code" "$s1" "overcast, 7 mph"
expect_text "the answer of the file shows its age" "$s1" "3 h ago"
expect_in "the words say that the new answer failed" "$(insp find surface="$s1" type=Text)" "no answer:"
expect_text "the days of an answer of less than a day are all shown" "$s1" "sun"
words_end=$(painted_of "$s1" weather-words | awk '{ print int($2 + $4) }')
plate_end=$(painted_of "$s1" panel-title-calendar | awk '{ print int($2) }')
expect_eq "and there is room for them in the panel" "$([ "$words_end" -lt "$plate_end" ] && echo yes || echo "$words_end, $plate_end")" "yes"
expect_node "the hours begin with the hour that it is now" "$s1" weather-hour-17
expect_no_node "and not with the hour of the answer" "$s1" weather-hour-14
expect_eq "one try was made, and it failed" "$(grep -c 'GET https://api.open-meteo.com' "$FAKE_LOG" 2>/dev/null || true)" "1"

finish "a failed request keeps the last answer with its age"
