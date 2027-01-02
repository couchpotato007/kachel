#!/usr/bin/env bash
# Without logind the suspend stage does nothing and shows nothing; the other stages go on.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/fs/home/user/.config/idle"
printf '{"mains_dim": 0, "mains_lock": 0, "mains_screens": 0, "mains_suspend": 1}' > "$TMP/fs/home/user/.config/idle/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-input.json" --fake dbus="$FAKES/no-services.json" --fake fs="$TMP/fs"
insp clock.advance by=70000 >/dev/null
settle
expect_eq "no suspend without logind" "$(grep -c '"method":"Suspend"' "$FAKE_LOG")" "0"
expect_eq "no message of a suspend without logind" "$(grep -c 'suspend' "$LOG")" "0"
stop_shell

finish "without logind the suspend is left out"
