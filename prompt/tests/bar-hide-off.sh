#!/usr/bin/env bash
# Hiding is off by default: the bar stays where it is when the pointer leaves it, however long the pointer stays away.
source "$(dirname "$0")/lib.sh"

export XDG_CONFIG_HOME="$TMP/config"
mkdir -p "$XDG_CONFIG_HOME/bar" "$XDG_CONFIG_HOME/kachel"
echo '{"modules":[],"position":"top","hide":false}' > "$XDG_CONFIG_HOME/bar/settings.json"

start_shell "$ROOT" --fake niri="$FAKES/niri-one.json" --fake time="$FAKES/clock.json"
pill_y() { painted_of bar-DP-1 clock | awk '{ print $2 }'; }
base=$(pill_y)
insp pointer surface=bar-DP-1 x=960 y=18 action=move >/dev/null; insp wait >/dev/null
insp pointer surface=bar-DP-1 x=960 y=-4 action=move >/dev/null; insp wait >/dev/null
insp clock.advance by=3000 >/dev/null; insp clock.advance settle=true >/dev/null
expect_num "off: the bar does not slide out after the pointer left it" "$(pill_y)" "$base"
expect_in "off: no bar is hidden" "$(insp state.get path=bar | head -1)" 'hidden_on = []'
stop_shell
finish
