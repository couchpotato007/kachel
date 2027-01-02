#!/usr/bin/env bash
# The time page of the settings on a computer with timedate1 (fake): the time zone is the one of the system, the network time
# is a switch that asks the system, and the clock has its own choices: seconds (a switch), 12 or 24 hours and the date format.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake dbus="$FAKES/timedate-berlin.json" --fake fs="$FAKES/region-root"
settings_call settings open time >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
T() { insp find surface="$W" type=Text; }
expect_in "the page is the time page" "$(T)" "time"
expect_in "the time zone is the one of the system" "$(T)" "Europe/Berlin"
expect_node "the network time is a switch" "$W" "time.ntp-switch"
expect_in "the clock shows 24 hours at first" "$(T)" "24 hours"
expect_in "the date format is the long one at first" "$(T)" "saturday 02 january"
expect_node "the seconds are a switch, off at first" "$W" "time.seconds-switch"

insp click surface="$W" node=#time.ntp-switch >/dev/null; insp wait >/dev/null
expect_in "a click on the network time asks the system to turn it off" "$(fake_log dbus SetNTP)" '"Bool":false'

insp click surface="$W" node=#time.seconds-switch >/dev/null; insp wait >/dev/null
expect_node "the seconds switch is still there after the change" "$W" "time.seconds-switch"
expect_eq "the seconds are kept by the shell and not sent to the system" "$(fake_log dbus SetNTP | grep -c .)" "1"
stop_shell

finish "the time page shows the zone and the clock, and a click asks the system for the network time"
