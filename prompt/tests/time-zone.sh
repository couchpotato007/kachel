#!/usr/bin/env bash
# The time zone on the time page: a choice of the zones of the system. Its list filters by typing, and Enter picks the first
# match; the system is asked with the name of the zone, and the zone shown is the one the system announces (the fake does not).
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/timedate-berlin.json" --fake fs="$FAKES/region-root"
settings_call settings open time >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
insp click surface="$W" node=#time.zone-choice >/dev/null; insp wait >/dev/null
popup_type "europe/paris"
P=$(popup_now)
expect_in "typed text lists the zone that matches" "$(insp find surface="$P" type=Text)" "Europe/Paris"
expect_not_in "typed text hides the zones that do not match" "$(insp find surface="$P" type=Text)" "America/New_York"
insp key surface="$P" key=Return >/dev/null; insp wait >/dev/null
expect_in "Enter asks the system for the zone that was picked" "$(fake_log dbus SetTimezone)" '"Str":"Europe/Paris"'
stop_shell

finish "the time zone is picked by typing, and the system is asked for it"
