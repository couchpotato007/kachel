#!/usr/bin/env bash
# A shell that stopped in the middle of a dim puts the level back when it starts: the record of the state directory holds
# the level before, and the record is cleared after the restore.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/fs/home/user/.local/state/kachel"
printf '{"dimmed": [{"name": "intel_backlight", "from": 0.4}]}' > "$TMP/fs/home/user/.local/state/kachel/idle-dim.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-input.json" --fake brightness="$FAKES/idle-backlight.json" --fake dbus="$FAKES/idle-login.json" \
  --fake fs="$TMP/fs"
settle
expect_in "the level before the dim is set at the start" "$(fake_log brightness)" '"level":400'
expect_in "the record is cleared" "$(fake_log fs)" '"text":"{\"dimmed\":[]}"'
stop_shell

finish "a dim that a stopped shell left is undone at the start"
