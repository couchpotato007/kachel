#!/usr/bin/env bash
# The dock by the keyboard alone: `dock focus` gives it the keys, Left and Right move over the icons, Enter starts or goes to
# the program, `p` pins it, Shift with Left moves a pinned program, `m` opens its menu, and Escape gives the keys back.
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
mkdir -p "$TMP/config/dock"
echo '{"enabled": true, "pins": ["firefox", "alacritty"]}' > "$TMP/config/dock/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-dock.json" --fake time="$FAKES/clock.json"
insp wait >/dev/null

settings_call dock focus >/dev/null 2>&1
insp wait >/dev/null
d=$(surface_of dock-firefox)
insp key surface="$d" key=Right >/dev/null; insp wait >/dev/null
insp key surface="$d" key=Return >/dev/null; insp wait >/dev/null
expect_in "Right then Enter starts the second icon, the pinned alacritty" "$(fake_log niri Spawn)" 'alacritty'

insp key surface="$d" key=Right >/dev/null; insp wait >/dev/null
insp key surface="$d" key=p >/dev/null; insp wait >/dev/null
settle
expect_in "p pins the running program under the focus" "$(cat "$TMP/config/dock/settings.json")" '"htop"'

insp key surface="$d" key=Left mods=shift >/dev/null; insp wait >/dev/null
settle
expect_in "Shift with Left moves the pinned program before the one before it" "$(cat "$TMP/config/dock/settings.json")" '"pins": ["firefox","htop","alacritty"]'

insp key surface="$d" key=m >/dev/null; insp wait >/dev/null
expect_in "m opens the menu of the focused program" "$(insp --json find id=dock-menu-new)" '"id":"dock-menu-new"'
insp key surface="$d" key=Escape >/dev/null; insp wait >/dev/null
expect_no_node "Escape closes the menu first" "$d" "dock-menu-new"

insp key surface="$d" key=Escape >/dev/null; insp wait >/dev/null
before=$(fake_log niri Spawn | wc -l)
insp key surface="$d" key=Return >/dev/null; insp wait >/dev/null
expect_eq "Escape gives the keys back: Enter then starts nothing" "$(fake_log niri Spawn | wc -l)" "$before"

finish "the dock by the keyboard alone"
