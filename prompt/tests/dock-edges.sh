#!/usr/bin/env bash
# The dock at a side: it stands in the middle of the left or the right edge, its icons stand in a column, the signs of a program
# stand in a column beside its icon, and Up and Down move over the icons.
source "$(dirname "$0")/lib.sh"

dock_surface() { insp --json find id=dock-pill | grep -oE '"surface":"panel-[0-9]+"' | head -1 | grep -oE 'panel-[0-9]+'; }

export KACHEL_APP_DIRS="$FAKES/apps"
mkdir -p "$TMP/config/dock"
echo '{"enabled": true, "monitors": "focused", "edge": "left", "pins": ["firefox", "alacritty"]}' > "$TMP/config/dock/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-dock.json" --fake time="$FAKES/clock.json"
insp wait >/dev/null
p=$(dock_surface)
read -r px py pw ph <<<"$(bounds_of "$p" dock-pill)"
expect_num "the dock at the left edge: its pill stands at the shadow's room from the edge" "$px" "20"
read -r fx fy _ _ <<<"$(bounds_of "$p" dock-firefox)"
read -r ax ay _ _ <<<"$(bounds_of "$p" dock-alacritty)"
expect_num "the icons stand in a column: the same x" "$fx" "$ax"
expect_eq "and the second icon is below the first" "$(python3 -c "print(int($ay > $fy))")" "1"
read -r s0x s0y s0w _ <<<"$(bounds_of "$p" dock-sign-firefox-0)"
read -r s1x s1y s1w _ <<<"$(bounds_of "$p" dock-sign-firefox-1)"
expect_num "the signs stand in a column beside the icon: the same middle" "$(python3 -c "print($s0x + $s0w / 2)")" "$(python3 -c "print($s1x + $s1w / 2)")"
expect_eq "and the second sign is below the first" "$(python3 -c "print(int($s1y > $s0y))")" "1"
expect_eq "the signs are beside the icon, to its right" "$(python3 -c "print(int($s0x > $fx))")" "1"
read -r _ _ s0w s0h <<<"$(bounds_of "$p" dock-sign-firefox-0)"
expect_eq "the underline of the focused sign at a side is 2 px wide" "$s0w" "2.0"
expect_eq "and 10 px high" "$s0h" "10.0"

settings_call dock focus >/dev/null 2>&1; insp wait >/dev/null; p=$(dock_surface)
insp key surface="$p" key=Down >/dev/null; insp wait >/dev/null
expect_eq "Down moves the cursor to the next icon" "$(value_of dock cursor)" "1"
insp key surface="$p" key=Up >/dev/null; insp wait >/dev/null
expect_eq "Up moves it back" "$(value_of dock cursor)" "0"
insp key surface="$p" key=Return >/dev/null; insp wait >/dev/null
expect_eq "Enter gives the keys back" "$(value_of dock keys_on)" "false"


# The right edge: the dock stands at the right, its popups open to the left, and Up and Down move over the icons.
stop_shell
echo '{"enabled": true, "monitors": "focused", "edge": "right", "pins": ["firefox", "alacritty"]}' > "$TMP/config/dock/settings.json"
start_shell "$ROOT" --fake niri="$FAKES/niri-dock.json" --fake time="$FAKES/clock.json"
insp wait >/dev/null
p=$(dock_surface)
expect_eq "at the right edge the dock is a panel at MiddleRight" "$(insp --json tree surface="$p" | grep -oE '"position":"[A-Za-z]+"' | head -1)" '"position":"MiddleRight"'
size_w=$(insp --json tree surface="$p" | grep -oE '"size":\{"w":[0-9.]+' | head -1 | grep -oE '[0-9.]+$')
read -r rx ry rw rh <<<"$(bounds_of "$p" dock-pill)"
expect_eq "its pill stands at the right: the room to the edge is the shadow's" "$(python3 -c "print(int($size_w - ($rx + $rw) <= 25))")" "1"
read -r fx fy _ _ <<<"$(bounds_of "$p" dock-firefox)"
insp pointer surface="$p" x=$(python3 -c "print(int($fx + 5))") y=$(python3 -c "print(int($fy + 5))") action=move >/dev/null; insp wait >/dev/null; settle
q=$(insp --json find id=dock-name-firefox | grep -oE '"surface":"popup-[0-9]+"' | head -1 | grep -oE 'popup-[0-9]+')
expect_in "the name of a program opens to the left, away from the edge" "$(insp --json tree surface="$q")" '"placement":"Left"'
expect_in "the name has its ground: the fill and the shadow of the floats" "$(insp --json tree surface="$q")" '"Shadow"'
insp pointer surface="$p" x=$(python3 -c "print(int($fx + 5))") y=$(python3 -c "print(int($fy + 5))") action=leave >/dev/null; insp wait >/dev/null
settings_call dock focus >/dev/null 2>&1; insp wait >/dev/null; p=$(dock_surface)
insp key surface="$p" key=Down >/dev/null; insp wait >/dev/null
expect_eq "Down moves the cursor to the next icon at the right edge too" "$(value_of dock cursor)" "1"
insp key surface="$p" key=Up >/dev/null; insp wait >/dev/null
expect_eq "Up moves it back" "$(value_of dock cursor)" "0"
insp key surface="$p" key=Escape >/dev/null; insp wait >/dev/null
stop_shell

finish "the dock at a side: a column of icons, a column of signs, Up and Down, and the right edge"
