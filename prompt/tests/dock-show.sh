#!/usr/bin/env bash
# The dock on: the pinned programs come first in their order, a line, then the running ones that are not pinned; a pinned program
# that is not installed is a letter. A click goes to the window of a program (the last one used, then the next), or starts it; a
# middle click starts a new window; a right click opens the menu, where close all asks first with more than one window.
source "$(dirname "$0")/lib.sh"

# dock_surface: the panel of the dock on the focused monitor (`panel-N`), found by the pill; a panel is a surface of its own.
dock_surface() { insp --json find id=dock-pill | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }

export KACHEL_APP_DIRS="$FAKES/apps"
mkdir -p "$TMP/config/dock"
echo '{"enabled": true, "monitors": "focused", "pins": ["firefox", "alacritty", "nothing-here"]}' > "$TMP/config/dock/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-dock.json" --fake time="$FAKES/clock.json"
insp wait >/dev/null

d=$(dock_surface)
expect_eq "the dock is on the focused monitor only" "$(insp --json find id=dock-pill | grep -oE '"surface":"panel-[0-9]+"' | sort -u | wc -l)" "1"
expect_node "the pinned firefox is an icon" "$d" "dock-firefox"
expect_node "the pinned alacritty is an icon even when it is not running" "$d" "dock-alacritty"
expect_node "a running program that is not pinned follows the pinned ones" "$d" "dock-htop"
expect_node "a pinned program that is not installed is still an icon" "$d" "dock-nothing-here"
expect_node "the line between the pinned and the running programs is there" "$d" "dock-pinned-end"
expect_node "firefox with two windows has a sign for each" "$d" "dock-sign-firefox-1"
expect_eq "and no third sign" "$(insp --json find surface="$d" id=dock-sign-firefox-2 | grep -c '"matches":\[{')" "0"
expect_node "an urgent window has its sign too" "$d" "dock-sign-htop-0"
expect_in "its first letter shows, as the icon of a program with none" "$(insp find surface="$d" type=Text)" 'text="n"'

insp click surface="$d" node=#dock-firefox >/dev/null; insp wait >/dev/null
expect_in "a click on a running program goes to its last window, the first" "$(fake_log niri FocusWindow)" '"FocusWindow":{"id":2}'
insp click surface="$d" node=#dock-firefox >/dev/null; insp wait >/dev/null
expect_in "a second click on the same program goes to the next window" "$(fake_log niri FocusWindow)" '"FocusWindow":{"id":3}'

insp click surface="$d" node=#dock-alacritty >/dev/null; insp wait >/dev/null
expect_in "a click on a pinned program that is not running starts it" "$(fake_log niri Spawn)" 'alacritty'

insp click surface="$d" node=#dock-firefox button=middle >/dev/null 2>&1; insp wait >/dev/null
expect_in "a middle click starts a new window of the program" "$(fake_log niri Spawn)" '"command":["firefox"]'

before=$(fake_log niri Spawn | wc -l)
insp click surface="$d" node=#dock-nothing-here >/dev/null; insp wait >/dev/null
expect_eq "a program that is not installed starts nothing" "$(fake_log niri Spawn | wc -l)" "$before"
expect_in "the reason shows in words" "$(insp find type=Text)" 'text="no program with the id `nothing-here` is listed"'

insp click surface="$d" node=#dock-firefox button=right >/dev/null 2>&1; insp wait >/dev/null
k=$(dock_surface)
expect_in "a right click opens the menu with the windows of the program" "$(insp --json find id=dock-menu-0)" '"id":"dock-menu-0"'
q=$(insp --json find id=dock-menu | grep -oE '"surface":"popup-[0-9]+"' | head -1 | grep -oE 'popup-[0-9]+')
expect_in "the menu has its ground: the fill and the shadow of the floats" "$(insp --json tree surface="$q")" '"Fill"'
# the menu rows: the two windows, pin, new window, close all
for _ in 1 2 3 4; do insp key surface="$k" key=Down >/dev/null; done
insp key surface="$k" key=Return >/dev/null; insp wait >/dev/null
expect_in "close all asks first, with more than one window" "$(insp find type=Text)" 'text="close 2 windows?"'
insp key surface="$k" key=Return >/dev/null; insp wait >/dev/null
expect_in "a second press closes the windows with niri's own action" "$(fake_log niri Spawn)" 'close-window'

# The signs and the line: the sign of the focused window is an underline at a row, wider than high; the line between the pinned and
# the running programs is as long as an icon, and the icons keep the same gap on both sides of it and between each other.
read -r ux uy uw uh <<<"$(bounds_of "$d" dock-sign-firefox-1)"
expect_eq "the sign of the focused window is an underline, 10 px wide" "$uw" "10.0"
expect_eq "and 2 px high" "$uh" "2.0"
read -r fx fy fw fh <<<"$(bounds_of "$d" dock-firefox)"
read -r ax ay aw ah <<<"$(bounds_of "$d" dock-alacritty)"
read -r lx ly lw lh <<<"$(bounds_of "$d" dock-pinned-end)"
read -r hx hy hw hh <<<"$(bounds_of "$d" dock-htop)"
expect_eq "the line is as long as an icon" "$lh" "$fh"
expect_eq "the gap between two icons is 8 px" "$(python3 -c "print(round($ax - ($fx + $fw), 1))")" "8.0"
expect_eq "the gap from the line to the next icon is the same" "$(python3 -c "print(round($hx - ($lx + $lw), 1))")" "8.0"

finish "the dock shows its programs, and a click goes to them"
