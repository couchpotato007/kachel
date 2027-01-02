#!/usr/bin/env bash
# The lock screen shows the clock and the date in the choices of the shell's clock: 12 hours with pm, and the date in numbers
# (the choices are kept in the file of the clock, which the lock screen reads when it starts).
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/config/clock"
printf '{"seconds": false, "hours": "12h", "date": "iso"}\n' > "$TMP/config/clock/settings.json"
start_lock "$ROOT/lock" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json" --fake dbus="$FAKES/session.json" --fake lock="$FAKES/lock.json"
expect_text "the lock screen shows the hour in 12 hours" lock-DP-1 "2:32 pm"
expect_text "the lock screen shows the date in the form of the clock" lock-DP-1 "2027-01-02"
stop_shell

finish "the lock screen follows the hours and the date of the clock"
