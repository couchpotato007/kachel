#!/usr/bin/env bash
# Without niri the dock still shows the programs the user pinned, with no window and no mark. A click on a pinned program
# does not break the dock. (kachel/apps answers Ok for a start in a headless run without niri: FINDINGS 480.)
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
mkdir -p "$TMP/config/dock"
echo '{"enabled": true, "pins": ["firefox"]}' > "$TMP/config/dock/settings.json"
start_shell "$ROOT" --fake time="$FAKES/clock.json"
insp wait >/dev/null

d=$(surface_of dock-firefox)
expect_node "the pinned program is an icon without niri" "$d" "dock-firefox"
expect_in "it has no menu window and no mark without niri" "$(insp --json find id=dock-menu-win-2)" '"matches":[]'
insp click surface="$d" node=#dock-firefox >/dev/null
insp wait >/dev/null
expect_node "the icon is still there after the click" "$d" "dock-firefox"
expect_no_text "the dock says no error for a start it could not check" "$d" "no programs"

finish "the dock without niri"
