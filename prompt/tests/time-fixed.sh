#!/usr/bin/env bash
# What the system manages on the time page is shown in words with its reason: a NixOS that sets the zone in its configuration
# answers without asking the system, and a system without a network time service shows the network time as words.
source "$(dirname "$0")/lib.sh"

# A NixOS computer (its configuration names the zone): the zone is words from the start, and the reason stands below the rows.
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/timedate-berlin.json" --fake fs="$FAKES/region-nixos"
settings_call settings open time >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
expect_in "the whole reason that the configuration sets the zone stands below the rows" "$(reason_of "$W" time-zone-reason)" "the configuration of the system sets the zone (time.timeZone"
expect_no_node "the zone is words, not a choice" "$W" "time.zone-choice"
expect_eq "the system is not asked for a zone the configuration sets" "$(fake_log dbus SetTimezone | grep -c .)" "0"
stop_shell

# A system without the network time service (CanNTP is false): the switch is words, with the reason.
NONTP="$TMP/timedate-nontp.json"
python3 - "$FAKES/timedate-berlin.json" "$NONTP" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
d["services"]["org.freedesktop.timedate1"]["objects"]["/org/freedesktop/timedate1"]["org.freedesktop.timedate1"]["properties"]["CanNTP"] = {"Bool": False}
json.dump(d, open(sys.argv[2], "w"))
PY
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$NONTP" --fake fs="$FAKES/region-root"
settings_call settings open time >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
expect_no_node "the network time is not a switch when the system has no service" "$W" "time.ntp-switch"
expect_in "the network time shows that the system has none" "$(insp find surface="$W" type=Text)" "not on this system"
stop_shell

finish "a zone the configuration sets and a network time the system lacks are shown in words, with the reason"
