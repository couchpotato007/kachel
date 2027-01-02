#!/usr/bin/env bash
# The dock hides itself: its pill slides out of the surface and leaves a strip of 2 px at the edge, where the pointer comes back.
# It goes out only after the wait of the bars (800 ms), so a pointer that slips off for a moment keeps it.
source "$(dirname "$0")/lib.sh"

# dock_surface: the panel of the dock on the focused monitor (`panel-N`), found by the pill.
dock_surface() { insp --json find id=dock-pill | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }

export KACHEL_APP_DIRS="$FAKES/apps"
mkdir -p "$TMP/config/dock"
echo '{"enabled": true, "monitors": "focused", "hide": true, "pins": ["firefox"]}' > "$TMP/config/dock/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-dock.json" --fake time="$FAKES/clock.json"
insp wait >/dev/null

# The pill is out of sight while `hidden` of the dock is true (its painted place is read in the pictures).
shown() { case "$(value_of dock hidden)" in true) echo out ;; *) echo in ;; esac; }
expect_eq "the hidden dock starts out of sight" "$(shown)" "out"
insp pointer surface=$(dock_surface) x=50 y=2 action=move >/dev/null; insp wait >/dev/null; settle
expect_eq "the pointer on the edge brings the pill out" "$(shown)" "in"
insp pointer surface=$(dock_surface) x=50 y=2 action=leave >/dev/null; insp wait >/dev/null
insp clock.advance by=300 >/dev/null; settle
expect_eq "a pointer that has just left keeps the pill for the wait" "$(shown)" "in"
insp clock.advance by=900 >/dev/null; settle
expect_eq "after the wait the pill goes out of sight again" "$(shown)" "out"

finish "the dock hides itself until the pointer comes to its edge"
