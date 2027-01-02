#!/usr/bin/env bash
# The pinned programs on the dock page: a click on a row does what Enter does, which is the first control of the row (up, for a
# pinned program). `dock toggle` switches the dock on and off and keeps its pins; on, it opens on the monitors.
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
mkdir -p "$TMP/config/dock"
echo '{"enabled": false, "monitors": "focused", "pins": ["firefox", "alacritty"]}' > "$TMP/config/dock/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-dock.json" --fake time="$FAKES/clock.json"
insp wait >/dev/null

settings_call settings open dock >/dev/null 2>&1; insp wait >/dev/null
w=$(settings_window)
expect_text "the page lists the pinned programs under their section" "$w" "pinned programs"
expect_node "the row of alacritty is on the page" "$w" "dock.pin.alacritty-name"
# rows: on, edge, monitors, hide, size, then the pinned programs in their order: alacritty is the sixth row
insp click surface="$w" node=#settings-rows-6 >/dev/null; insp wait >/dev/null; settle
expect_in "a click on the row moves alacritty up, as Enter does" "$(cat "$TMP/config/dock/settings.json")" '"pins": ["alacritty","firefox"]'

settings_call dock toggle >/dev/null 2>&1; insp wait >/dev/null; settle
expect_in "dock toggle switches the dock on and keeps its pins" "$(cat "$TMP/config/dock/settings.json")" '"enabled": true'
expect_eq "a dock that is switched on shows on the monitor" "$(insp --json find id=dock-pill | grep -c '"matches":\[{')" "1"
settings_call dock toggle >/dev/null 2>&1; insp wait >/dev/null; settle
expect_in "toggle again switches it off, the pins stay" "$(cat "$TMP/config/dock/settings.json")" '"pins": ["alacritty","firefox"]'

finish "the dock page and its toggle"
