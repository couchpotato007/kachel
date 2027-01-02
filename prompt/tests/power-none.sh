#!/usr/bin/env bash
# A computer without a battery and without UPower or logind: the power page shows its times and no line of the power
# services; no battery, no limit, no profile, no devices, and no lid line.
source "$(dirname "$0")/lib.sh"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-input.json" --fake dbus="$FAKES/no-services.json"
settings_call settings open power >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
T() { insp find surface="$W" type=Text; }
expect_in "the times of the stages are still shown" "$(T)" "5 min"
expect_not_in "no battery line without a battery" "$(T)" "% left"
expect_not_in "no charge limit without a battery" "$(T)" "charge limit"
expect_not_in "no profile without the profiles service" "$(T)" "profile"
expect_not_in "no lid line without logind" "$(T)" "set by the system"
stop_shell

finish "the power page without a battery and without its services leaves their lines out"
