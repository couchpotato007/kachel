#!/usr/bin/env bash
# The room the dock reserves at its edge: its panel has an exclusive zone while the dock stays in sight, and none while it hides
# itself. At the edge of the bar the dock is a panel of its own at that edge (the headless placement leaves the bar's height free,
# as the compositor does). The zone follows the settings while the dock is open.
source "$(dirname "$0")/lib.sh"

dock_surface() { insp --json find id=dock-pill | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }
zone_of() { insp --json tree surface="$1" | grep -oE '"exclusive_zone":[0-9.]+' | head -1 | grep -oE '[0-9.]+$'; }

export KACHEL_APP_DIRS="$FAKES/apps"
mkdir -p "$TMP/config/dock"
echo '{"enabled": true, "monitors": "focused", "edge": "top", "hide": false, "pins": ["firefox"]}' > "$TMP/config/dock/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-dock.json" --fake time="$FAKES/clock.json"
insp wait >/dev/null

p=$(dock_surface)
expect_eq "with hide off the dock reserves room at its edge" "$(python3 -c "print(int(float('$(zone_of "$p")') > 0))")" "1"
expect_eq "at the top edge the dock is a panel at TopCenter, beside the bar of its output" "$(insp --json tree surface="$p" | grep -oE '"position":"[A-Za-z]+"' | head -1)" '"position":"TopCenter"'
expect_eq "the bar at the same edge is a surface of its own" "$(insp --json tree surface=bar-DP-1 | grep -c '"size"')" "1"
expect_eq "the dock is a surface of its own, not in the bar" "$(insp --json find surface=bar-DP-1 id=dock-pill | grep -c '"matches":\[{')" "1"

settings_call settings open dock >/dev/null 2>&1; insp wait >/dev/null
w=$(settings_window)
insp click surface="$w" node=#settings-rows-3 >/dev/null; insp wait >/dev/null; settle
expect_in "the hide switch writes the file" "$(cat "$TMP/config/dock/settings.json")" '"hide": true'
p=$(dock_surface)
expect_eq "with hide on the dock reserves no room, while it is open" "$(zone_of "$p")" "0.0"
expect_eq "the bar is still there beside the dock" "$(insp --json tree surface=bar-DP-1 | grep -c '"size"')" "1"

insp click surface="$w" node=#settings-rows-3 >/dev/null; insp wait >/dev/null; settle
p=$(dock_surface)
expect_eq "switched off again, the room comes back at once" "$(python3 -c "print(int(float('$(zone_of "$p")') > 0))")" "1"

finish "the dock reserves room at its edge, and none while it hides; the bar keeps its own"
