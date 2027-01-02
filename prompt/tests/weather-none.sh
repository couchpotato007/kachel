#!/usr/bin/env bash
# Without a place the weather is off: no request is sent, no block is drawn under the calendar, and the module of the bar is not
# shown even when the user has put it into the bar.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/config/bar"
python3 -I -c 'import json; print(json.dumps({"position": "top", "hide": False, "modules": [
  {"name": "prompt", "group": "left"}, {"name": "workspaces", "group": "left"}, {"name": "title", "group": "left"},
  {"name": "media", "group": "right"}, {"name": "tray", "group": "right"}, {"name": "battery", "group": "right"},
  {"name": "bluetooth", "group": "right"}, {"name": "notifications", "group": "right"}, {"name": "network", "group": "right"},
  {"name": "sound", "group": "right"}, {"name": "control", "group": "right"}, {"name": "clock", "group": "right"},
  {"name": "weather", "group": "right"}, {"name": "load", "group": "off"}, {"name": "visualizer", "group": "off"}]}))' >"$TMP/config/bar/settings.json"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake http="$FAKES/weather-http.json"
s1=$(stage_of DP-1)
expect_no_node "the module of the weather is left out without a place" bar-DP-1 weather-pill

insp click surface=bar-DP-1 node=#clock-pill >/dev/null
settle
expect_no_node "the calendar has no weather without a place" "$s1" weather-now
expect_text "the calendar itself is still there" "$s1" "january 2027"
expect_eq "no request is sent without a place" "$(grep -c 'GET https://api.open-meteo.com' "$FAKE_LOG" 2>/dev/null || true)" ""

finish "no place, no weather"
