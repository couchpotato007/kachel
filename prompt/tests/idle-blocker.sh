#!/usr/bin/env bash
# A program that holds the machine awake (a logind block on the idle state) stops the dim and the suspend while it holds it.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/fs/home/user/.config/idle"
printf '{"mains_dim": 1, "mains_lock": 0, "mains_screens": 0, "mains_suspend": 2}' > "$TMP/fs/home/user/.config/idle/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-input.json" --fake brightness="$FAKES/idle-backlight.json" --fake dbus="$FAKES/idle-blocker.json" \
  --fake fs="$TMP/fs"
insp clock.advance by=150000 >/dev/null
settle
expect_eq "a program holds the machine awake: no dim" "$(fake_log brightness | grep -c '"Brightness"')" "0"
expect_eq "a program holds the machine awake: no suspend" "$(grep -c '"method":"Suspend"' "$FAKE_LOG")" "0"
settings_call settings open power >/dev/null 2>&1
insp wait >/dev/null
expect_in "the page names the program that keeps the machine awake" "$(insp find surface="$(settings_window)" type=Text)" "kept awake by"
expect_in "by its name" "$(insp find surface="$(settings_window)" type=Text)" "Firefox"
stop_shell

finish "a program that holds the machine awake stops the dim and the suspend"
