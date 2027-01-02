#!/usr/bin/env bash
# Two monitors with the bar at the bottom: a panel opens on the monitor of the call (the focused one), and a click on the bar of
# the other monitor opens it there; each panel hangs from the bottom edge of its own stage, and the other stage stays empty.
source "$(dirname "$0")/lib.sh"

export XDG_CONFIG_HOME="$TMP/config"
mkdir -p "$XDG_CONFIG_HOME/bar" "$XDG_CONFIG_HOME/kachel"
echo '{"modules":[],"position":"bottom","hide":false}' > "$XDG_CONFIG_HOME/bar/settings.json"

start_shell "$ROOT" --fake niri="$FAKES/niri-two.json" --fake time="$FAKES/clock.json"
s1=$(stage_of DP-1)
s2=$(stage_of DP-2)
expect_eq "the two monitors have a stage each" "$([ -n "$s1" ] && [ -n "$s2" ] && [ "$s1" != "$s2" ] && echo yes)" "yes"

# By call: the control center opens on the focused monitor.
kachel call --socket "$SOCK" panels toggle control >/dev/null 2>&1; insp wait >/dev/null
open_on() { for s in "$s1" "$s2"; do insp --json tree surface="$s" | grep -q '"id":"control-content"' && echo "$s"; done; }
call_on=$(open_on)
expect_eq "the call opens the control center on one monitor" "$([ -n "$call_on" ] && echo yes)" "yes"
stage_h() { insp --json tree surface="$1" | grep -oE '"size":\{"w":[0-9.]+,"h":[0-9.]+' | head -1 | grep -oE '[0-9.]+$'; }
frame_bottom() { local f; f=$(bounds_of "$1" panel-frame); awk '{ print $2 + $4 }' <<< "$f"; }
expect_num "the call's panel hangs from the bottom of its stage" "$(frame_bottom "$call_on")" "$(stage_h "$call_on")"
kachel call --socket "$SOCK" panels close >/dev/null 2>&1; insp wait >/dev/null

# By click: the bar of the second monitor opens the control center there, and the first stage keeps nothing.
insp click surface=bar-DP-2 node=#control-pill >/dev/null; insp wait >/dev/null
click_on=$(open_on)
expect_eq "the click opens the control center on the monitor of its bar" "$click_on" "$s2"
expect_num "the click's panel hangs from the bottom of the second stage" "$(frame_bottom "$s2")" "$(stage_h "$s2")"
expect_eq "the first monitor keeps no panel" "$(open_on | grep -c "$s1")" "0"
stop_shell
finish
