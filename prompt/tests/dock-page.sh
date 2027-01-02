#!/usr/bin/env bash
# The dock page of the settings: its switch turns the dock on, which then shows on both monitors, and the file keeps the value.
# Without niri the dock still shows its pinned programs; a click on one says in words that it cannot start.
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
start_shell "$ROOT" --fake niri="$FAKES/niri-dock.json" --fake time="$FAKES/clock.json"
insp wait >/dev/null

expect_eq "the dock is off at the start" "$(insp --json find id=dock-pill | grep -c "\"matches\":\[{")" "0"
settings_call settings open dock >/dev/null 2>&1
insp wait >/dev/null
w=$(settings_window)
expect_text "the dock page shows its switch row" "$w" "dock"
expect_node "the page has the switch" "$w" "dock.on-switch"
insp click surface="$w" node=#settings-rows-0 >/dev/null
insp wait >/dev/null
settle
expect_in "the switch writes the dock's file" "$(cat "$TMP/config/dock/settings.json" 2>/dev/null)" '"enabled": true'
expect_eq "the dock shows on both monitors" "$(insp --json find id=dock-pill | grep -oE '"surface":"panel-[0-9]+"' | sort -u | wc -l)" "2"
finish "the dock page switches the dock on for every monitor"
