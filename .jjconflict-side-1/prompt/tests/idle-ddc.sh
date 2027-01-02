#!/usr/bin/env bash
# A monitor over DDC/CI takes delay_ms for each write. An activity in the middle of a glide (at 61.3 s, the first write is
# set at 61 s) puts the monitor back to the level from before, and no step of the glide runs after the restore. A reading
# right after a set is the level that was asked for (the brightness guide), so the rule that counts every level of the
# glide as ours is pinned by the unit test in idle/rules.kl (is_ours); this test keeps the restore on a slow monitor.
source "$(dirname "$0")/lib.sh"

mkdir -p "$TMP/fs/home/user/.config/idle"
printf '{"mains_dim": 1, "mains_lock": 0, "mains_screens": 0, "mains_suspend": 0}' > "$TMP/fs/home/user/.config/idle/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json" \
  --fake idle="$FAKES/idle-middle.json" --fake brightness="$FAKES/idle-ddc.json" --fake dbus="$FAKES/idle-login.json" \
  --fake fs="$TMP/fs"
insp clock.advance by=61000 >/dev/null
expect_in "the dim has set the monitor" "$(insp --json state.get path=idle)" '"dimmed":[{"from":0.4'
insp clock.advance by=3000 >/dev/null
settle
expect_in "the monitor goes back to the level from before" "$(insp --json state.get path=idle)" '"value":0.4'
expect_in "the last write to the monitor is the level from before" "$(fake_log brightness | tail -1)" '"level":400'
before=$(fake_log brightness | grep -c '"Brightness"')
insp clock.advance by=5000 >/dev/null
settle
expect_eq "no step of the glide runs after the restore" "$(fake_log brightness | grep -c '"Brightness"')" "$before"
stop_shell

finish "a monitor on a slow DDC bus is given back at the activity in the middle of the glide"
