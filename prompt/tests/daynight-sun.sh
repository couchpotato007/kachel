#!/usr/bin/env bash
# Light and dark by the sun: the mode is light in the day and dark at night at the place, at the solstices of Hannover, at the
# equator in March and in Tromsø, where the sun stays up in June and down in December. The change comes on a timer while the
# shell runs. The times are the fake clock's, in UTC; the answers are what the sun does at the place (checked by hand: Hannover's
# sunset on 2027-06-21 is 19:47 UTC, its sunrise on 2027-12-21 is 07:29 UTC).
source "$(dirname "$0")/lib.sh"

# mode_at START LAT LON: the mode the shell has when it starts at START, with light and dark by the sun at the place.
mode_at() {
  local clock="$TMP/clock-$RANDOM.json"
  printf '{"start": "%s", "tz": "UTC", "until": "2028-01-01T00:00:00Z"}\n' "$1" >"$clock"
  mkdir -p "$TMP/config/place" "$TMP/config/daynight"
  printf '{"place": {"name": "here", "latitude": %s, "longitude": %s}}\n' "$2" "$3" >"$TMP/config/place/settings.json"
  printf '{"shade": "WithSun"}\n' >"$TMP/config/daynight/settings.json"
  start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$clock" --fake nightlight="$FAKES/day-nightlight.json"
  insp wait >/dev/null
  insp --json state.get path=themes | grep -oE '"dark":(true|false)' | head -1 | cut -d: -f2
  stop_shell
  rm -f "$TMP/config/place/settings.json" "$TMP/config/daynight/settings.json"
}

expect_eq "Hannover at noon in June is light" "$(mode_at 2027-06-21T10:00:00Z 52.37 9.73)" "false"
expect_eq "Hannover at 23:00 in June is dark" "$(mode_at 2027-06-21T21:00:00Z 52.37 9.73)" "true"
expect_eq "Hannover at noon in December is light" "$(mode_at 2027-12-21T11:00:00Z 52.37 9.73)" "false"
expect_eq "Hannover at 18:00 in December is dark" "$(mode_at 2027-12-21T17:00:00Z 52.37 9.73)" "true"
expect_eq "the equator at noon in March is light" "$(mode_at 2027-03-20T12:00:00Z 0 0)" "false"
expect_eq "the equator at midnight in March is dark" "$(mode_at 2027-03-21T00:00:00Z 0 0)" "true"
expect_eq "Tromsø at midnight in June is light: the sun stays up" "$(mode_at 2027-06-21T00:00:00Z 69.65 18.96)" "false"
expect_eq "Tromsø at noon in December is dark: the sun stays down" "$(mode_at 2027-12-21T12:00:00Z 69.65 18.96)" "true"

# The change comes on the timer: started at 19:30 UTC in June, the sun sets at 19:47 UTC, and the mode is dark half an hour on.
clock="$TMP/clock-timer.json"
printf '{"start": "2027-06-21T19:30:00Z", "tz": "UTC", "until": "2028-01-01T00:00:00Z"}\n' >"$clock"
mkdir -p "$TMP/config/place" "$TMP/config/daynight"
printf '{"place": {"name": "here", "latitude": 52.37, "longitude": 9.73}}\n' >"$TMP/config/place/settings.json"
printf '{"shade": "WithSun"}\n' >"$TMP/config/daynight/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$clock" --fake nightlight="$FAKES/day-nightlight.json"
insp wait >/dev/null
expect_in "before the sunset the mode is light" "$(insp --json state.get path=themes)" '"dark":false'
insp clock.advance by=1800000 >/dev/null; settle; sleep 0.2; settle
expect_in "half an hour on, after the sunset, the mode is dark" "$(insp --json state.get path=themes)" '"dark":true'
stop_shell

finish "light and dark by the sun at the solstices, the equator and Tromsø, and on the timer"
