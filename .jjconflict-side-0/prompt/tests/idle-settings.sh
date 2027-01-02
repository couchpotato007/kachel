#!/usr/bin/env bash
# The page "power" of the settings: eight times, mains and battery, each with a note in minutes or "never". Enter goes into the
# page, Right and Left move a time to the next choice, and the change is written to the file `idle` of the user. A time that
# comes after a later stage is shown with a hint, and is kept. A broken file is shown with its reason.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/fs/home/user/.config/idle"
printf '{"mains_lock": 20}' > "$TMP/fs/home/user/.config/idle/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-input.json" --fake dbus="$FAKES/idle-login.json" --fake fs="$TMP/fs"
settings_call settings open power >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
expect_node "the page opens" "$W" settings-title
expect_in "the row of the mains dim shows its time" "$(insp find surface="$W" id=settings-rows-0-note)" "5 min"
expect_in "a time the file has is shown" "$(insp find surface="$W" id=settings-rows-1-note)" "20 min"
expect_in "the hint says the screens come before the lock" "$(insp find surface="$W" type=Text)" "mains: screens off"

key() { insp key surface="$W" key="$1" >/dev/null; insp wait >/dev/null; }
key Return
key Right
expect_in "Right moves the dim of the mains to the next choice" "$(insp find surface="$W" id=settings-rows-0-note)" "10 min"
expect_in "the change is written to the file of the user" "$(fake_log fs)" 'mains_dim\": 10'
key Left
key Left
key Left
key Left
expect_in "Left moves it to never" "$(insp find surface="$W" id=settings-rows-0-note)" "never"
key r
expect_in "r takes the user's time away" "$(insp find surface="$W" id=settings-rows-0-note)" "5 min"
stop_shell

# A broken file: the reason is shown on the page, and the stages use the last good values (the defaults).
printf '{"mains_dim": 61}' > "$TMP/fs/home/user/.config/idle/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-input.json" --fake dbus="$FAKES/idle-login.json" --fake fs="$TMP/fs"
settings_call settings open power >/dev/null 2>&1
insp wait >/dev/null
W=$(settings_window)
expect_in "the reason of a broken file is shown" "$(insp find surface="$W" type=Text)" "idle.mains_dim must be 0 to 60 minutes, 0 is never, not 61"
expect_in "the shell runs on with the default time" "$(insp find surface="$W" id=settings-rows-0-note)" "5 min"
stop_shell

finish "the power page sets the times, shows the hints and the broken file"
