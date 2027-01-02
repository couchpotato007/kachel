#!/usr/bin/env bash
# A computer without a battery: UPower has no battery device, so the power supply is always the mains and the mains times
# are used. A battery time that is set in the file does not apply, and the dim on the mains time comes as usual.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/fs/home/user/.config/idle"
printf '{"mains_dim": 1, "mains_lock": 0, "mains_screens": 0, "mains_suspend": 0, "battery_dim": 0, "battery_lock": 0, "battery_screens": 0, "battery_suspend": 0}' > "$TMP/fs/home/user/.config/idle/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-back.json" --fake brightness="$FAKES/idle-backlight.json" --fake dbus="$FAKES/idle-nobattery.json" \
  --fake fs="$TMP/fs"
insp clock.advance by=61000 >/dev/null
settle
expect_eq "without a battery the mains dim runs: the glide has eight steps" "$(fake_log brightness | grep -c '"Brightness"')" "8"
expect_in "the glide ends at 30 % of the level" "$(fake_log brightness | tail -1)" '"level":120'
stop_shell

finish "a computer without a battery uses the mains times"
