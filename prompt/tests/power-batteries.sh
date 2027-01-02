#!/usr/bin/env bash
# Two batteries and no profile service: the battery line shows the computer's battery, the details name each battery, the
# charge limit is a row only for the battery that has one, and the profile line is left out without the service.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-input.json" --fake dbus="$FAKES/power-two.json"
settings_call settings open power >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
T() { insp find surface="$W" type=Text; }
insp click surface="$W" node=#power.details-fold >/dev/null; insp wait >/dev/null
expect_in "the first battery is named with its health" "$(T)" "health 92 %"
expect_in "the second battery is named in the details" "$(T)" "Second battery"
expect_in "the second battery shows its health and its cycles" "$(T)" "health 80 %, 45 cycles"
expect_node "the charge limit is a row for the battery that has one" "$W" "power.limit-0-switch"
expect_no_node "and none for the battery that has no limit" "$W" "power.limit-1-switch"
expect_not_in "no profile line without the profile service" "$(T)" "balanced"
stop_shell

finish "two batteries: each is shown, the limit only for the one that has it, no profile without the service"
