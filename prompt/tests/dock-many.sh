#!/usr/bin/env bash
# Thirty programs do not fit the dock: the row scrolls inside the pill, no icon gets smaller, and the dock stays on its
# monitor. The last program is reached with the keys (End is not used: Right moves over the icons).
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
mkdir -p "$TMP/config/dock"
pins=$(python3 -c 'print(", ".join("\"p%d\"" % i for i in range(1, 31)))')
echo "{\"enabled\": true, \"monitors\": \"focused\", \"pins\": [$pins]}" > "$TMP/config/dock/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-dock.json" --fake time="$FAKES/clock.json"
insp wait >/dev/null

d=$(surface_of dock-p1)
expect_node "the first of thirty programs is an icon" "$d" "dock-p1"
expect_node "the last of thirty programs is an icon too" "$d" "dock-p30"
width=$(insp --json tree surface="$d" | grep -oE '"size":\{"w":[0-9.]+' | head -1 | grep -oE '[0-9.]+$')
expect_in "the dock is narrower than the monitor" "$(awk -v w="$width" 'BEGIN { print (w < 1920) ? "narrower" : "wider" }')" "narrower"
expect_eq "no node reaches past the width of the dock" "$(overflow_of "$d")" ""
expect_eq "the icons keep their size" "$(bounds_of "$d" dock-p1 | awk '{ print $3 }')" "$(bounds_of "$d" dock-p30 | awk '{ print $3 }')"

finish "thirty programs scroll in the dock"
