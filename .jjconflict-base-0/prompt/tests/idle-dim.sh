#!/usr/bin/env bash
# The dim: when the user has been idle for the dim time, the backlight glides down to 30 % of its level in 2 s, in steps.
# The first activity brings the level back at once, and the record of the dim is written and cleared in the state directory.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/fs/home/user/.config/idle"
printf '{"mains_dim": 1, "mains_lock": 0, "mains_screens": 0, "mains_suspend": 0}' > "$TMP/fs/home/user/.config/idle/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-back.json" --fake brightness="$FAKES/idle-backlight.json" --fake dbus="$FAKES/idle-login.json" \
  --fake fs="$TMP/fs"
insp clock.advance by=30000 >/dev/null
settle
expect_eq "no dim before the dim time" "$(fake_log brightness | grep -c '"Brightness"')" "0"

insp clock.advance by=31500 >/dev/null
settle
expect_eq "the glide has eight steps" "$(fake_log brightness | grep -c '"Brightness"')" "8"
expect_in "the glide ends at 30 % of the level" "$(fake_log brightness | tail -1)" '"level":120'
expect_in "the record of the dim is written" "$(cat "$FAKE_LOG")" '"WriteFile"'

insp clock.advance by=8000 >/dev/null
settle
expect_eq "the activity after 70 s brings the level back at once" "$(fake_log brightness | tail -1 | grep -c '"level":400')" "1"
expect_eq "the restore is one set" "$(fake_log brightness | grep -c '"Brightness"')" "9"

insp clock.advance by=5000 >/dev/null
settle
expect_eq "nothing is set again while the user is active" "$(fake_log brightness | grep -c '"Brightness"')" "9"
stop_shell

finish "the dim glides to 30 % and comes back at once with the activity"
