#!/usr/bin/env bash
# The lid of the power page: the choice in its own file takes logind's block on the lid. When the lid closes, the shell runs
# the choice: "suspend" asks logind to suspend (the fake logs the call), and "system" holds nothing back, so logind's rule
# applies and the shell does nothing. The block is logged as an Inhibit of the lid switch. Nothing real is suspended.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/config/power-buttons"
printf '{"lid": "suspend"}' > "$TMP/config/power-buttons/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-laptop.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-input.json" --fake dbus="$FAKES/power-laptop.json"
insp wait >/dev/null
insp clock.advance by=1000 >/dev/null; insp wait >/dev/null
expect_in "the block of the lid is asked from logind" "$(fake_log dbus Inhibit)" "handle-lid-switch"
expect_in "the lid closes and the choice suspends the machine through logind" "$(fake_log dbus Suspend)" "\"method\":\"Suspend\""
stop_shell

mkdir -p "$TMP/config/power-buttons"
printf '{"lid": "system"}' > "$TMP/config/power-buttons/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-laptop.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-input.json" --fake dbus="$FAKES/power-laptop.json"
insp wait >/dev/null
insp clock.advance by=1000 >/dev/null; insp wait >/dev/null
expect_not_in "system holds no block on the lid" "$(fake_log dbus Inhibit)" "handle-lid-switch"
expect_not_in "system does nothing when the lid closes" "$(fake_log dbus Suspend)" "\"method\":\"Suspend\""
stop_shell

finish "the lid choice takes the block, and runs its action when the lid closes"
