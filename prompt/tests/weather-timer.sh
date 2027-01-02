#!/usr/bin/env bash
# The answer is asked for again when it is due: here the file's answer is 29 minutes old, so the next request comes a minute
# later, then every half hour after each answer, and after a failure a minute, then two minutes more, on the fake clock.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/config/place" "$TMP/config/bar" "$TMP/config/weather-cache"
printf '{"place": {"name": "Hannover", "latitude": 52.37, "longitude": 9.73}}\n' >"$TMP/config/place/settings.json"
python3 -I -c 'import json; print(json.dumps({"position": "top", "hide": False, "modules": [
  {"name": "prompt", "group": "left"}, {"name": "workspaces", "group": "left"}, {"name": "title", "group": "left"},
  {"name": "media", "group": "right"}, {"name": "tray", "group": "right"}, {"name": "battery", "group": "right"},
  {"name": "bluetooth", "group": "right"}, {"name": "notifications", "group": "right"}, {"name": "network", "group": "right"},
  {"name": "sound", "group": "right"}, {"name": "control", "group": "right"}, {"name": "clock", "group": "right"},
  {"name": "weather", "group": "right"}, {"name": "load", "group": "off"}, {"name": "visualizer", "group": "off"}]}))' >"$TMP/config/bar/settings.json"
now=$(date -u -d 2027-01-02T14:32:00Z +%s)
python3 -I -c 'import json, sys; print(json.dumps({"at": int(sys.argv[1]) - 1740, "spot": "52.37,9.73", "body": open(sys.argv[2]).read()}))' \
  "$now" "$FAKES/weather/forecast.json" >"$TMP/config/weather-cache/settings.json"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake http="$FAKES/weather-http.json"
# The requests of the service in the fake log: 0 while there is none or no log yet.
requests() { local c; c=$(grep -c 'GET https://api.open-meteo.com' "$FAKE_LOG" 2>/dev/null); echo "${c:-0}"; }
expect_eq "no request while the answer of the file is young enough" "$(requests)" "0"

expect_eq "no request at the start, while the answer is not yet due" "$(requests)" "0"
insp clock.advance by=59000 >/dev/null
expect_eq "no request a second before the minute" "$(requests)" "0"
insp clock.advance by=2000 >/dev/null
expect_eq "the answer is asked for when it is due, a minute later" "$(requests)" "1"
insp clock.advance by=1700000 >/dev/null
expect_eq "not again before the half hour after the answer" "$(requests)" "1"
insp clock.advance by=200000 >/dev/null
expect_eq "the half hour after the answer has passed, the request fails and is sent again a minute later" "$(requests)" "3"
insp clock.advance by=70000 >/dev/null
expect_eq "after the second failure it waits two minutes" "$(requests)" "3"
insp clock.advance by=20000 >/dev/null
expect_eq "the third try comes two minutes after the second" "$(requests)" "4"

finish "the answer is asked for when it is due"
