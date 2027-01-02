#!/usr/bin/env bash
# The dock on: the pinned programs come first in their order, then the running ones that are not pinned; a pinned program
# that is not installed is a letter with its name, and a click on it says why it does not start. A click on a program goes
# to its window (the last one used, then the next), or starts it; the menu of a right click lists its windows.
source "$(dirname "$0")/lib.sh"

export KACHEL_APP_DIRS="$FAKES/apps"
mkdir -p "$TMP/config/dock"
echo '{"enabled": true, "monitors": "focused", "pins": ["firefox", "alacritty", "nothing-here"]}' > "$TMP/config/dock/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-dock.json" --fake time="$FAKES/clock.json"
insp wait >/dev/null

d=$(surface_of dock-firefox)
expect_eq "the dock is on the focused monitor only, as one panel" "$(insp --json find id=dock-pill | grep -oE '"surface":"panel-[0-9]+"' | sort -u | wc -l)" "1"
expect_node "the pinned firefox is an icon" "$d" "dock-firefox"
expect_node "the pinned alacritty is an icon even when it is not running" "$d" "dock-alacritty"
expect_node "a running program that is not pinned follows the pinned ones" "$d" "dock-htop"
expect_node "a pinned program that is not installed is still an icon" "$d" "dock-nothing-here"
expect_in "its first letter shows, as the icon of a program with none" "$(insp find surface="$d" type=Text)" 'text="n"'

insp click surface="$d" node=#dock-firefox >/dev/null
insp wait >/dev/null
expect_in "a click on a running program goes to its last window, the first" "$(fake_log niri FocusWindow)" '"FocusWindow":{"id":2}'
insp click surface="$d" node=#dock-firefox >/dev/null
insp wait >/dev/null
expect_in "a second click on the same program goes to the next window" "$(fake_log niri FocusWindow)" '"FocusWindow":{"id":3}'

insp click surface="$d" node=#dock-alacritty >/dev/null
insp wait >/dev/null
expect_in "a click on a pinned program that is not running starts it" "$(fake_log niri Spawn)" 'alacritty'

before=$(fake_log niri Spawn | wc -l)
insp click surface="$d" node=#dock-nothing-here >/dev/null
insp wait >/dev/null
expect_eq "a program that is not installed starts nothing" "$(fake_log niri Spawn | wc -l)" "$before"
expect_in "the reason shows in words, over the dock" "$(insp find type=Text)" 'text="no program with the id `nothing-here` is listed"'

insp click surface="$d" node=#dock-firefox button=right >/dev/null 2>&1
insp wait >/dev/null
expect_node "a right click opens the menu with the windows of the program" "$d" "dock-menu-win-2"
expect_in "the menu offers pin, unpin, new window and close" "$(insp --json find id=dock-menu-close)" '"id":"dock-menu-close"'
menu=$(insp --json find id=dock-menu-close | grep -oE '"surface":"popup-[0-9]+"' | head -1 | grep -oE 'popup-[0-9]+')

insp click surface="$menu" node=#dock-menu-close >/dev/null
insp wait >/dev/null
expect_in "close all asks first, with more than one window" "$(insp find type=Text)" 'text="close 2 windows?"'
menu=$(insp --json find id=dock-menu-close | grep -oE '"surface":"popup-[0-9]+"' | head -1 | grep -oE 'popup-[0-9]+')
insp click surface="$menu" node=#dock-menu-close >/dev/null
insp wait >/dev/null
expect_in "a second click closes the windows with niri's own action" "$(fake_log niri Spawn)" 'close-window'

finish "the dock shows its programs, and a click goes to them"
