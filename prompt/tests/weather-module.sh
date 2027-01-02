#!/usr/bin/env bash
# The weather in the bar: a module that the user has put into the bar shows the sign and the temperature of the place, and a
# click on it opens the calendar with the weather under it.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/config/place" "$TMP/config/bar"
printf '{"place": {"name": "Hannover", "latitude": 52.37, "longitude": 9.73}}\n' >"$TMP/config/place/settings.json"
python3 -I -c 'import json; print(json.dumps({"position": "top", "hide": False, "modules": [
  {"name": "prompt", "group": "left"}, {"name": "workspaces", "group": "left"}, {"name": "title", "group": "left"},
  {"name": "media", "group": "right"}, {"name": "tray", "group": "right"}, {"name": "battery", "group": "right"},
  {"name": "bluetooth", "group": "right"}, {"name": "notifications", "group": "right"}, {"name": "network", "group": "right"},
  {"name": "sound", "group": "right"}, {"name": "control", "group": "right"}, {"name": "clock", "group": "right"},
  {"name": "weather", "group": "right"}, {"name": "load", "group": "off"}, {"name": "visualizer", "group": "off"}]}))' >"$TMP/config/bar/settings.json"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake http="$FAKES/weather-http.json"
s1=$(stage_of DP-1)
settle
expect_node "the weather is a module of the bar once the user has put it in" bar-DP-1 weather-pill
expect_text "the module shows the temperature in whole degrees" bar-DP-1 "5°"

insp click surface=bar-DP-1 node=#weather-pill >/dev/null
settle
expect_text "a click on the module opens the calendar" "$s1" "january 2027"
expect_text "and its weather is under the calendar" "$s1" "5 °C"

finish "the weather module of the bar"
