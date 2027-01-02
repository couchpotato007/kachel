#!/usr/bin/env bash
# The dock hides itself: its pill is out of sight, and only a strip of the edge is left for the pointer; the pointer on the
# strip brings the pill out, and it goes back when the pointer leaves. Its settings page turns the hiding and the edge.
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
mkdir -p "$TMP/config/dock"
echo '{"enabled": true, "monitors": "focused", "hide": true, "pins": ["firefox"]}' > "$TMP/config/dock/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-dock.json" --fake time="$FAKES/clock.json"
insp wait >/dev/null

d=$(surface_of dock-pill)
# the surface is a strip of the dock mark, 4 px: the pill is moved out of it (a pill that shows starts at y 10)
expect_in "the hidden dock is a thin strip at the edge" "$(insp --json tree surface="$d" | grep -oE '"size":\{"w":[0-9.]+,"h":[0-9.]+' | head -1)" '"h":4'
expect_eq "the pill is moved out of the strip" "$(painted_of "$d" dock-pill | awk '{ print ($2 < 30) ? "in" : "out" }')" "out"

insp pointer surface="$d" x=20 y=1 action=move >/dev/null; insp wait >/dev/null
settle
expect_eq "the pointer on the strip brings the pill out" "$(painted_of "$d" dock-pill | awk '{ print ($2 < 30) ? "in" : "out" }')" "in"
insp pointer surface="$d" x=400 y=-300 action=move >/dev/null; insp wait >/dev/null
settle
expect_eq "and it goes back when the pointer leaves" "$(painted_of "$d" dock-pill | awk '{ print ($2 < 30) ? "in" : "out" }')" "out"

finish "the dock hides itself until the pointer comes to its edge"
