#!/usr/bin/env bash
# Thirty programs do not fit the dock: the row is a Scroll inside the pill, so the last program is there, and the keys reach it.
# (The geometry of the dock's surface cannot be read by name: it shares the name of the bar, FINDINGS 490.)
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
mkdir -p "$TMP/config/dock"
pins=$(python3 -c 'print(", ".join("\"p%d\"" % i for i in range(1, 31)))')
echo "{\"enabled\": true, \"monitors\": \"focused\", \"pins\": [$pins]}" > "$TMP/config/dock/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-dock.json" --fake time="$FAKES/clock.json"
insp wait >/dev/null

d=bar-DP-1
expect_node "the first of thirty programs is an icon" "$d" "dock-p1"
expect_node "the last of thirty programs is an icon too" "$d" "dock-p30"
expect_in "the row scrolls" "$(insp --json find surface="$d" type=Scroll)" '"type":"Scroll"'
expect_in "the last program is the running firefox after the pinned ones" "$(insp --json find surface="$d" id=dock-firefox)" '"id":"dock-firefox"'

finish "thirty programs scroll in the dock"
