#!/usr/bin/env bash
# The time page when the system refuses its question: a refused time zone (polkit does not allow it) is shown in its row with the
# words of the system. On a computer without timedate1 the system rows are left out and the clock stays.
source "$(dirname "$0")/lib.sh"

REFUSED="$TMP/timedate-refused.json"
python3 - "$FAKES/timedate-berlin.json" "$REFUSED" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
d["services"]["org.freedesktop.timedate1"]["objects"]["/org/freedesktop/timedate1"]["org.freedesktop.timedate1"]["methods"]["SetTimezone"] = {
  "error": {"name": "org.freedesktop.PolicyKit1.Error.NotAuthorized", "message": "not authorized to set the time zone"}}
json.dump(d, open(sys.argv[2], "w"))
PY
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$REFUSED" --fake fs="$FAKES/region-root"
settings_call settings open time >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
insp click surface="$W" node=#time.zone-choice >/dev/null; insp wait >/dev/null
popup_type "europe/paris"
P=$(popup_now)
popup_click time.zone-choice-list-list-rows-0-name
insp wait >/dev/null
expect_in "the refusal of the system stands below the rows, in its words" "$(reason_of "$W" time-zone-reason)" "not authorized to set the time zone"
expect_in "the zone in use is still the one of the system" "$(insp find surface="$W" type=Text)" "Europe/Berlin"
stop_shell

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json"
settings_call settings open time >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
expect_no_node "without timedate1 there is no time zone row" "$W" "time.zone-choice"
expect_no_node "without timedate1 there is no network time row" "$W" "time.ntp-switch"
expect_node "the clock rows stay without timedate1" "$W" "time.seconds-switch"
settings_call settings open language >/dev/null 2>&1; insp wait >/dev/null
W=$(settings_window)
expect_no_node "without locale1 there is no language row" "$W" "lang.language-choice"
expect_node "the keyboard layouts stay without locale1" "$W" "lang.add-fold"
stop_shell

finish "a refused zone is shown in its row, and a computer without timedate1 keeps the clock rows only"
