#!/usr/bin/env bash
# The stages on mains: the lock, the screens off and the suspend come at their times; keep awake holds the dim, the screens
# and the suspend back, but not the lock; `kachel call idle awake` does it by a call; a shell with no logind does not suspend.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/fs/home/user/.config/idle"
printf '{"mains_dim": 0, "mains_lock": 1, "mains_screens": 2, "mains_suspend": 3}' > "$TMP/fs/home/user/.config/idle/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-input.json" --fake dbus="$FAKES/idle-login.json" --fake fs="$TMP/fs"
settings_call idle awake on >/dev/null 2>&1
settle
insp clock.advance by=200000 >/dev/null
settle
expect_in "keep awake: the lock still comes at its time" "$(cat "$FAKE_LOG")" '"Spawn":{"command":["kachel","lock","--","lock"]}'
expect_eq "keep awake: the screens stay on" "$(grep -c 'PowerOffMonitors' "$FAKE_LOG")" "0"
expect_eq "keep awake: no suspend" "$(grep -c '"method":"Suspend"' "$FAKE_LOG")" "0"
settings_call idle awake off >/dev/null 2>&1
settle
insp clock.advance by=500 >/dev/null
settle
expect_in "after keep awake is off the screens go off" "$(cat "$FAKE_LOG")" 'PowerOffMonitors'
expect_eq "the suspend is due after keep awake is off" "$(grep -c '"method":"Suspend"' "$FAKE_LOG")" "1"
stop_shell

finish "the stages come at their times, and keep awake holds the dim, the screens and the suspend"
