#!/usr/bin/env bash
# The battery's times are the ones in use on battery. A change of the power supply counts from the change: the suspend
# that is set for the battery comes a minute after the change, not at the mains' time.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/fs/home/user/.config/idle"
printf '{"mains_dim": 0, "mains_lock": 0, "mains_screens": 0, "mains_suspend": 0, "battery_dim": 0, "battery_lock": 0, "battery_screens": 0, "battery_suspend": 1}' > "$TMP/fs/home/user/.config/idle/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-input.json" --fake dbus="$FAKES/idle-battery.json" --fake fs="$TMP/fs"
insp clock.advance by=69000 >/dev/null
settle
expect_eq "on mains the suspend is never" "$(grep -c '"method":"Suspend"' "$FAKE_LOG")" "0"
insp clock.advance by=60000 >/dev/null
settle
expect_eq "on battery the suspend is not due before a minute after the change" "$(grep -c '"method":"Suspend"' "$FAKE_LOG")" "0"
insp clock.advance by=3000 >/dev/null
settle
expect_eq "on battery the suspend comes a minute after the change" "$(grep -c '"method":"Suspend"' "$FAKE_LOG")" "1"
stop_shell

finish "the battery's times are used after a change of the power supply, counted from the change"
