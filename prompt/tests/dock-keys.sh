#!/usr/bin/env bash
# The dock by the keyboard alone: `dock focus` gives the keys to a panel over the dock, Left and Right move over the icons, Enter
# starts or goes to the program and gives the keys back, `p` pins it, Shift with Left moves a pinned program, `m` opens its menu,
# where Up, Down and Enter choose and Escape closes; Escape without a menu gives the keys back.
source "$(dirname "$0")/lib.sh"

dock_surface() { insp --json find id=dock-pill | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }

export KACHEL_APP_DIRS="$FAKES/apps"
mkdir -p "$TMP/config/dock"
echo '{"enabled": true, "monitors": "focused", "pins": ["firefox", "alacritty"]}' > "$TMP/config/dock/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-dock.json" --fake time="$FAKES/clock.json"
insp wait >/dev/null

settings_call dock focus >/dev/null 2>&1; insp wait >/dev/null
k=$(dock_surface)
expect_eq "dock focus gives the keys to the dock" "$(value_of dock keys_on)" "true"
insp key surface="$k" key=Right >/dev/null; insp wait >/dev/null
insp key surface="$k" key=Return >/dev/null; insp wait >/dev/null
expect_in "Right then Enter starts the second icon, the pinned alacritty" "$(fake_log niri Spawn)" 'alacritty'
expect_eq "after Enter the keys go back" "$(value_of dock keys_on)" "false"

settings_call dock focus >/dev/null 2>&1; insp wait >/dev/null; k=$(dock_surface)
insp key surface="$k" key=Right >/dev/null; insp key surface="$k" key=Right >/dev/null; insp wait >/dev/null
insp key surface="$k" key=p >/dev/null; insp wait >/dev/null; settle
expect_in "p pins the running program under the focus" "$(cat "$TMP/config/dock/settings.json")" '"htop"'

insp key surface="$k" key=Left mods=shift >/dev/null; insp wait >/dev/null; settle
expect_in "Shift with Left moves the pinned program before the one before it" "$(cat "$TMP/config/dock/settings.json")" '"pins": ["firefox","htop","alacritty"]'

insp key surface="$k" key=m >/dev/null; insp wait >/dev/null
expect_in "m opens the menu of the focused program" "$(insp --json find id=dock-menu-0)" '"id":"dock-menu-0"'
insp key surface="$k" key=Down >/dev/null; insp wait >/dev/null
expect_eq "Down moves the cursor of the menu" "$(value_of dock menu_focus)" "1"
insp key surface="$k" key=Escape >/dev/null; insp wait >/dev/null
expect_eq "Escape closes the menu, and the keys stay" "$(value_of dock menu_app)" '""'
expect_eq "the keys stay with the dock after the menu closes" "$(value_of dock keys_on)" "true"
insp key surface="$k" key=Escape >/dev/null; insp wait >/dev/null
expect_eq "Escape gives the keys back" "$(value_of dock keys_on)" "false"

finish "the dock by the keyboard alone"
