#!/usr/bin/env bash
# The night light by the day: it follows the sun of the place or fixed times; a hand switch (the call `nightlight toggle`) holds
# until the next change of the plan and is kept over a restart; without a place the sun is no plan, and the light is off.
# The times are the fake clock's, in UTC. At Hannover the sun sets at 19:47 UTC on 2027-06-21 and rises at 02:58 UTC the next day.
source "$(dirname "$0")/lib.sh"

write_settings() {
  mkdir -p "$TMP/config/place" "$TMP/config/daynight"
  printf '{"place": {"name": "here", "latitude": 52.37, "longitude": 9.73}}\n' >"$TMP/config/place/settings.json"
  printf '%s\n' "$1" >"$TMP/config/daynight/settings.json"
}

# night_start START [SETTINGS]: the shell starts at START; with SETTINGS its files are written first, without them the files of the
# last start stay (a restart keeps the hold of the file).
night_start() {
  local clock="$TMP/clock-$RANDOM.json"
  printf '{"start": "%s", "tz": "UTC", "until": "2028-01-01T00:00:00Z"}\n' "$1" >"$clock"
  if [ -n "${2:-}" ]; then write_settings "$2"; fi
  start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$clock" --fake nightlight="$FAKES/day-nightlight.json"
  insp wait >/dev/null
}

# the last line of the fake night light's log: what the light was last asked to do.
last_night() { fake_log nightlight | tail -1; }

night_start 2027-06-21T20:00:00Z '{"night": "Sun"}'
expect_in "the sun's plan warms the light at 20:00 UTC, after the sunset" "$(fake_log nightlight)" '"set":4000'

# A hand switch turns the light off, and holds: half an hour on, with no change of the plan, the light stays off.
settings_call nightlight toggle >/dev/null 2>&1; settle
expect_eq "the hand switch gives the colours back" "$(last_night)" '{"Nightlight":"off"}'
insp clock.advance by=1800000 >/dev/null; settle; sleep 0.2; settle
expect_eq "half an hour on the hold still holds" "$(last_night)" '{"Nightlight":"off"}'

stop_shell

# After a restart, the hold is kept: the shell does not warm the light again at 20:30 UTC.
night_start 2027-06-21T20:30:00Z
expect_eq "a restart keeps the hold" "$(last_night)" '{"Nightlight":"off"}'

# The hold ends at the next change of the plan: the sunrise (the day, no warmth), and then the sunset of the next day warms again.
sets=$(fake_log nightlight | grep -c '"set"')
insp clock.advance by=23400000 >/dev/null; settle; sleep 0.2; settle
expect_eq "the sunrise ends the hold without a warmth" "$(fake_log nightlight | grep -c '"set"')" "$sets"
insp clock.advance by=84600000 >/dev/null; settle; sleep 0.2; settle
expect_eq "the next sunset warms the light again" "$(fake_log nightlight | grep -c '"set"')" "$((sets + 1))"
stop_shell

# The toggle of a steady warmth is a setting: on, then off, and the light is asked to glide over two seconds.
night_start 2027-06-21T12:00:00Z '{"night": "Off"}'
settings_call nightlight toggle >/dev/null 2>&1; settle
expect_eq "the call turns the night light on with a glide of 2 s" "$(last_night)" '{"Nightlight":{"set":4000,"over_ms":2000}}'
settings_call nightlight toggle >/dev/null 2>&1; settle
expect_eq "a second call gives the colours back" "$(last_night)" '{"Nightlight":"off"}'
stop_shell

# Fixed times: from 22:00 to 06:00 the light is warm, and it is not by day.
night_start 2027-06-21T23:00:00Z '{"night": "Times", "night_from": 1320, "night_to": 360}'
expect_in "at 23:00 UTC the fixed night is warm" "$(fake_log nightlight)" '"set":4000'
stop_shell
night_start 2027-06-21T12:00:00Z '{"night": "Times", "night_from": 1320, "night_to": 360}'
expect_not_in "at noon the fixed night is not warm" "$(fake_log nightlight)" '"set"'
stop_shell

# The warmth of the night light is the one of the settings: 3600 K when the sun warms it.
night_start 2027-06-21T20:00:00Z '{"night": "Sun", "kelvin": 3600}'
expect_in "the sun's plan warms the light to the warmth of the settings" "$(fake_log nightlight)" '"set":3600'
stop_shell

# The sun without a place is no plan: the light is off, and nothing is warm.
clock="$TMP/clock-noplace.json"
printf '{"start": "2027-06-21T20:00:00Z", "tz": "UTC", "until": "2028-01-01T00:00:00Z"}\n' >"$clock"
mkdir -p "$TMP/config/daynight"; rm -f "$TMP/config/place/settings.json"
printf '{"night": "Sun"}\n' >"$TMP/config/daynight/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$clock" --fake nightlight="$FAKES/day-nightlight.json"
insp wait >/dev/null
expect_not_in "without a place the light is not warm" "$(fake_log nightlight)" '"set"'
stop_shell

finish "the night light by the sun and fixed times, with a hand switch that holds"
