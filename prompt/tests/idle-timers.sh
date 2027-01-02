#!/usr/bin/env bash
# The idle part wakes on a timer only when it must: the blocker poll (ListInhibitors, every 5 s) starts 30 s before the first
# stage, and never for an active user. With an active user and with a user idle but far from the first stage, no blocker poll
# runs and no stage acts: no dim (brightness), no lock (spawn), no screens off (niri), no suspend.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/fs/home/user/.config/idle"
printf '{"mains_dim": 5, "mains_lock": 10, "mains_screens": 11, "mains_suspend": 15}' > "$TMP/fs/home/user/.config/idle/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-active.json" --fake brightness="$FAKES/idle-ddc.json" --fake dbus="$FAKES/idle-login.json" \
  --fake fs="$TMP/fs"
for t in 20000 60000 60000 60000 60000; do insp clock.advance by=$t >/dev/null; done
expect_eq "an active user: no blocker poll in five minutes" "$(fake_log dbus | grep -c ListInhibitors)" "0"
expect_eq "an active user: no brightness set" "$(fake_log brightness | grep -c '"Brightness"')" "0"
expect_eq "an active user: no screens off" "$(fake_log niri | grep -c PowerOffMonitors)" "0"
expect_eq "an active user: no lock" "$(fake_log niri | grep -c '"lock"')" "0"
stop_shell

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-input.json" --fake brightness="$FAKES/idle-ddc.json" --fake dbus="$FAKES/idle-login.json" \
  --fake fs="$TMP/fs"
for t in 20000 60000 60000 60000; do insp clock.advance by=$t >/dev/null; done
expect_eq "a user idle 200 s, far from the dim at 5 min: no blocker poll yet" "$(fake_log dbus | grep -c ListInhibitors)" "0"
insp clock.advance by=90000 >/dev/null
expect_eq "the blocker poll starts 30 s before the dim" "$(( $(fake_log dbus | grep -c ListInhibitors) > 0 ))" "1"
stop_shell

finish "the idle stages wake on a timer only near the first stage, never for an active user"
