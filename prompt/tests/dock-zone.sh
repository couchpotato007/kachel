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

# The stage of the panels lies on the whole monitor, one bar below its edge, whichever edge the dock takes.
stage_place() {
  insp --json tree | python3 -c "
import json, sys
def has(node): return node.get('id') == 'panel-frame' or any(has(c) for c in node.get('children', []))
for s in json.load(sys.stdin)['surfaces'].values():
    if s.get('kind') == 'panel' and s.get('output') == 'DP-1' and has(s['root']):
        print(s['position']['x'], s['position']['y'], s['size']['w'])"
}
at_top=$(stage_place)
echo '{"enabled": true, "monitors": "focused", "edge": "left", "hide": false, "pins": ["firefox"]}' > "$TMP/config/dock/settings.json"
settle; insp wait >/dev/null; settle
expect_eq "the dock is at the left now" "$(insp --json tree surface="$(dock_surface)" | grep -oE '"position":"[A-Za-z]+"' | head -1)" '"position":"MiddleLeft"'
expect_eq "a dock at the left does not move the stage" "$(stage_place)" "$at_top"
expect_eq "the stage starts at the left edge, right below the bar" "$(echo "$at_top" | cut -d' ' -f1,2)" "0.0 $(insp --json tree surface=bar-DP-1 | python3 -c "import json,sys; t=json.load(sys.stdin); t=t.get('surfaces',{}).get('bar-DP-1',t); print(float(t['size']['h']))")"

finish "the dock reserves room at its edge, and none while it hides; the bar keeps its own"
